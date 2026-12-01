//! Credit-card spending from Cal (cal-online.co.il): the purchases of the
//! last days, the next debit of every card, and that sum without installment
//! payments (tashlumim).
//!
//! Plain HTTPS + JSON, the calls Cal's own web app makes (no browser):
//! 1. user name + password → a session token (no SMS code),
//! 2. the cards,
//! 3. per card this month's and next month's billing cycles, and the charges
//!    not cleared yet.
//!
//! Amounts are in agorot (1/100 ₪).

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

use crate::date::Date;

pub const LOGIN_URL: &str = "https://api-cc.cal-online.co.il/Authentication/api/login/regularLogin";
pub const CARDS_URL: &str = "https://api.cal-online.co.il/Authentication/api/account/init";
pub const CYCLE_URL: &str = "https://api.cal-online.co.il/Transactions/api/transactionsDetails/getCardTransactionsDetails";
pub const PENDING_URL: &str = "https://api.cal-online.co.il/Transactions/api/approvals/getClearanceRequests";
/// Headers Cal's web app sends with every call; `Http` implementations send them too.
pub const SITE_ID: &str = "09031987-273E-2311-906C-8AF85B17C8D9";
pub const ORIGIN: &str = "https://digital-web.cal-online.co.il";

/// Days in `Spend::recent`, today included.
pub const RECENT_DAYS: i64 = 3;
/// `trnTypeCode` of an installment payment ("תשלומים").
const INSTALLMENTS: &str = "8";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Spend {
    /// Purchases of the last `RECENT_DAYS` days, those not cleared yet too;
    /// a purchase in installments at its full price.
    pub recent: i64,
    /// The next debit of every card, summed.
    pub period: i64,
    /// Installment payments in `period`.
    pub installments: i64,
}

impl Spend {
    /// `period` without the installment payments.
    pub fn without_installments(&self) -> i64 {
        self.period - self.installments
    }
}

/// One HTTPS POST of a JSON body with `Content-Type: application/json`,
/// `X-Site-Id: SITE_ID`, `Origin: ORIGIN` and, when given, `Authorization:
/// auth`. Returns the response body.
pub trait Http {
    fn post_json(&mut self, url: &str, auth: Option<&str>, body: &str) -> Result<Vec<u8>>;
}

/// One purchase (or one installment payment of it) in a billing cycle.
#[derive(Debug, Clone, PartialEq)]
pub struct Charge {
    pub purchased: Date,
    /// What this cycle debits for it.
    pub amount: i64,
    /// The purchase's full price.
    pub price: i64,
    /// Installments: (this payment, of how many); `None` for a plain purchase.
    pub payment: Option<(u32, u32)>,
}

/// One debit of one card and the charges in it.
#[derive(Debug, Clone, PartialEq)]
pub struct Cycle {
    pub card: usize,
    pub debit: Date,
    pub charges: Vec<Charge>,
}

/// A charge not cleared yet (in shekels only; one in another currency has no
/// shekel amount yet and is left out).
#[derive(Debug, Clone, PartialEq)]
pub struct Pending {
    pub purchased: Date,
    pub amount: i64,
}

/// Logs in, reads every card and sums (`Spend`) as of local date `today`.
/// `device_id` is any UUID (Cal's web app sends a random one).
pub fn fetch(http: &mut impl Http, user: &str, password: &str, device_id: &str, today: Date) -> Result<Spend> {
    let login = json!({ "username": user, "password": password, "uuid": device_id, "newPassword": null });
    let r = call(http, "login", LOGIN_URL, None, &login).context("wrong user name or password?")?;
    let token = r["result"]["calConnectToken"].as_str().filter(|t| !t.is_empty()).context("login: no session token")?;
    let auth = format!("CALAuthScheme {token}");

    let r = call(http, "cards", CARDS_URL, Some(&auth), &json!({}))?;
    let cards: Vec<String> = r["result"]["cards"]
        .as_array()
        .context("cards: no list")?
        .iter()
        .filter_map(|c| c["cardUniqueId"].as_str().map(str::to_string))
        .collect();

    let next = Date::from_days(Date { day: 1, ..today }.days_since_epoch() + 31);
    let mut cycles = Vec::new();
    for (i, card) in cards.iter().enumerate() {
        for (month, year) in [(today.month, today.year), (next.month, next.year)] {
            let body = json!({ "cardUniqueId": card, "month": month.to_string(), "year": year.to_string() });
            let r = call(http, "transactions", CYCLE_URL, Some(&auth), &body)?;
            cycles.extend(parse_cycles(i, &r));
        }
    }
    // charges not cleared yet only add to `recent`: without them the rest still counts
    let pending = match call(http, "pending", PENDING_URL, Some(&auth), &json!({ "cardUniqueIDArray": cards })) {
        Ok(r) => parse_pending(&r),
        Err(e) => {
            log::warn!("cards: {e:#}");
            Vec::new()
        }
    };
    Ok(summarize(cards.len(), &cycles, &pending, today))
}

/// POSTs `body`; the reply must be JSON with `statusCode` 1 (96: nothing to
/// show, also fine). Errors never include the body (it holds the password).
fn call(http: &mut impl Http, what: &str, url: &str, auth: Option<&str>, body: &Value) -> Result<Value> {
    let reply = http.post_json(url, auth, &body.to_string()).with_context(|| format!("{what}: request failed"))?;
    let v: Value = serde_json::from_slice(&reply).with_context(|| format!("{what}: not JSON"))?;
    match v["statusCode"].as_i64() {
        Some(1 | 96) => Ok(v),
        code => bail!("{what}: status {code:?} {}", v["title"].as_str().or(v["statusDescription"].as_str()).unwrap_or("")),
    }
}

fn agorot(v: &Value) -> i64 {
    (v.as_f64().unwrap_or(0.0) * 100.0).round() as i64
}

/// `"2026-11-30T19:25:00"` → 30 Nov 2026.
fn date(v: &Value) -> Option<Date> {
    let s = v.as_str()?;
    Some(Date { year: s.get(0..4)?.parse().ok()?, month: s.get(5..7)?.parse().ok()?, day: s.get(8..10)?.parse().ok()? })
}

/// The billing cycles of one card's month (`getCardTransactionsDetails`).
pub fn parse_cycles(card: usize, r: &Value) -> Vec<Cycle> {
    let accounts = r["result"]["bankAccounts"].as_array().map(Vec::as_slice).unwrap_or_default();
    accounts
        .iter()
        .flat_map(|a| a["debitDates"].as_array().map(Vec::as_slice).unwrap_or_default())
        .filter_map(|d| {
            let charges = d["transactions"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .filter_map(|t| {
                    let payments = t["numOfPayments"].as_u64().unwrap_or(0) as u32;
                    let installments = payments > 0 || t["trnTypeCode"].as_str() == Some(INSTALLMENTS);
                    Some(Charge {
                        purchased: date(&t["trnPurchaseDate"])?,
                        amount: agorot(&t["amtBeforeConvAndIndex"]),
                        price: agorot(&t["trnAmt"]),
                        payment: installments.then(|| (t["curPaymentNum"].as_u64().unwrap_or(1) as u32, payments)),
                    })
                })
                .collect();
            Some(Cycle { card, debit: date(&d["date"])?, charges })
        })
        .collect()
}

/// Charges not cleared yet (`getClearanceRequests`), shekel ones only.
pub fn parse_pending(r: &Value) -> Vec<Pending> {
    let cards = r["result"]["cardsList"].as_array().map(Vec::as_slice).unwrap_or_default();
    cards
        .iter()
        .flat_map(|c| c["authDetalisList"].as_array().map(Vec::as_slice).unwrap_or_default())
        .filter(|t| t["trnCurrencySymbol"].as_str() == Some("₪"))
        .filter_map(|t| Some(Pending { purchased: date(&t["trnPurchaseDate"])?, amount: agorot(&t["trnAmt"]) }))
        .collect()
}

/// The sums as of local date `today`: a card's period is its next debit on or
/// after today; a purchase counts once in `recent` (in installments: at its
/// full price, with its first payment).
pub fn summarize(cards: usize, cycles: &[Cycle], pending: &[Pending], today: Date) -> Spend {
    let mut s = Spend::default();
    for card in 0..cards {
        let next = cycles.iter().filter(|c| c.card == card && c.debit >= today).min_by_key(|c| c.debit);
        for ch in next.map(|c| c.charges.as_slice()).unwrap_or_default() {
            s.period += ch.amount;
            if ch.payment.is_some() {
                s.installments += ch.amount;
            }
        }
    }
    let since = Date::from_days(today.days_since_epoch() - (RECENT_DAYS - 1));
    for ch in cycles.iter().flat_map(|c| &c.charges).filter(|ch| ch.purchased >= since) {
        s.recent += match ch.payment {
            None => ch.amount,
            Some((1, _)) => ch.price,
            Some(_) => 0,
        };
    }
    s.recent += pending.iter().filter(|p| p.purchased >= since).map(|p| p.amount).sum::<i64>();
    s
}

/// `1234567` → `"₪12,346"` (whole shekels, thousands separated).
pub fn shekels(agorot: i64) -> String {
    let n = (agorot as f64 / 100.0).round() as i64;
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    format!("{}₪{out}", if n < 0 { "-" } else { "" })
}

/// The line over the events box, e.g. `"3 days ₪168 · to pay ₪12,346 · without installments ₪11,111"`.
pub fn label(s: &Spend) -> String {
    format!(
        "{RECENT_DAYS} days {} · to pay {} · without installments {}",
        shekels(s.recent),
        shekels(s.period),
        shekels(s.without_installments())
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const TODAY: Date = Date { year: 2026, month: 12, day: 1 };

    fn d(month: u8, day: u8) -> Date {
        Date { year: 2026, month, day }
    }

    fn tx(purchased: &str, amount: f64, price: f64, code: &str, payment: u64, payments: u64) -> Value {
        json!({ "trnPurchaseDate": purchased, "amtBeforeConvAndIndex": amount, "trnAmt": price,
                "trnTypeCode": code, "curPaymentNum": payment, "numOfPayments": payments })
    }

    fn month(debit: &str, txs: Vec<Value>) -> Value {
        json!({ "statusCode": 1, "result": { "bankAccounts": [ {
            "debitDates": [ { "date": debit, "transactions": txs } ],
            "immidiateDebits": { "debitDays": [] } } ] } })
    }

    #[test]
    fn a_month_parses_into_its_cycle_and_charges() {
        let r = month(
            "2026-12-10T00:00:00",
            vec![
                tx("2026-11-30T19:25:00", 28.8, 28.8, "5", 0, 0),
                tx("2026-11-20T10:00:00", 374.75, 1499.0, "8", 1, 4),
                tx("bad date", 1.0, 1.0, "5", 0, 0),
            ],
        );
        let c = parse_cycles(2, &r);
        assert_eq!(c.len(), 1);
        assert_eq!((c[0].card, c[0].debit), (2, d(12, 10)));
        assert_eq!(
            c[0].charges,
            vec![
                Charge { purchased: d(11, 30), amount: 2880, price: 2880, payment: None },
                Charge { purchased: d(11, 20), amount: 37475, price: 149_900, payment: Some((1, 4)) },
            ]
        );
    }

    #[test]
    fn only_shekel_charges_not_cleared_yet_count() {
        let r = json!({ "statusCode": 1, "result": { "cardsList": [ { "authDetalisList": [
            { "trnPurchaseDate": "2026-12-01T15:54:22", "trnAmt": 100, "trnCurrencySymbol": "₪" },
            { "trnPurchaseDate": "2026-12-01T09:00:00", "trnAmt": 20, "trnCurrencySymbol": "$" } ] } ] } });
        assert_eq!(parse_pending(&r), vec![Pending { purchased: d(12, 1), amount: 10_000 }]);
    }

    fn cycles() -> Vec<Cycle> {
        let plain = |m, day, amount| Charge { purchased: d(m, day), amount, price: amount, payment: None };
        vec![
            // card 0: debit tomorrow; the January cycle is not yet the period
            Cycle { card: 0, debit: d(12, 2), charges: vec![plain(11, 5, 50_000), plain(11, 7, 10_360)] },
            Cycle { card: 0, debit: d(1, 2).with_year(2027), charges: vec![] },
            // card 1: plain purchases and installments; the installments' next payments in January
            Cycle {
                card: 1,
                debit: d(12, 10),
                charges: vec![
                    plain(11, 28, 28_320),
                    plain(11, 29, 1_030),
                    plain(11, 30, 2_880),
                    Charge { purchased: d(11, 30), amount: 25_000, price: 100_000, payment: Some((1, 4)) },
                    Charge { purchased: d(9, 16), amount: 22_454, price: 179_630, payment: Some((3, 8)) },
                ],
            },
            Cycle {
                card: 1,
                debit: d(1, 10).with_year(2027),
                charges: vec![
                    Charge { purchased: d(11, 30), amount: 25_000, price: 100_000, payment: Some((2, 4)) },
                    Charge { purchased: d(9, 16), amount: 22_454, price: 179_630, payment: Some((4, 8)) },
                ],
            },
            // card 2: nothing
            Cycle { card: 2, debit: d(12, 10), charges: vec![] },
        ]
    }

    impl Date {
        fn with_year(self, year: i32) -> Date {
            Date { year, ..self }
        }
    }

    #[test]
    fn the_period_is_every_cards_next_debit_and_installments_are_split_out() {
        let s = summarize(3, &cycles(), &[], TODAY);
        assert_eq!(s.period, 60_360 + 28_320 + 1_030 + 2_880 + 25_000 + 22_454);
        assert_eq!(s.installments, 25_000 + 22_454);
        assert_eq!(s.without_installments(), 60_360 + 28_320 + 1_030 + 2_880);
    }

    #[test]
    fn after_its_debit_day_a_card_counts_its_next_cycle() {
        let s = summarize(3, &cycles(), &[], d(12, 3));
        // card 0: January (empty); card 1: still 10 Dec
        assert_eq!(s.period, 28_320 + 1_030 + 2_880 + 25_000 + 22_454);
    }

    #[test]
    fn the_last_3_days_count_each_purchase_once_installments_at_full_price() {
        let pending = [Pending { purchased: d(12, 1), amount: 10_000 }, Pending { purchased: d(11, 20), amount: 999 }];
        let s = summarize(3, &cycles(), &pending, TODAY);
        // 29.11-01.12: 10.30 + 28.80 + the 1,000 purchase in 4 payments + 100 pending
        assert_eq!(s.recent, 1_030 + 2_880 + 100_000 + 10_000);
    }

    #[test]
    fn amounts_show_in_whole_shekels_with_thousands() {
        assert_eq!(shekels(1_234_567), "₪12,346");
        assert_eq!(shekels(16_789), "₪168");
        assert_eq!(shekels(0), "₪0");
        assert_eq!(shekels(123_456_789), "₪1,234,568");
        assert_eq!(shekels(-5_000), "-₪50");
        let s = Spend { recent: 16_789, period: 1_234_567, installments: 123_456 };
        assert_eq!(label(&s), "3 days ₪168 · to pay ₪12,346 · without installments ₪11,111");
    }

    /// Replies in call order; records what was asked.
    struct Fake {
        replies: Vec<Value>,
        asked: Vec<(String, Option<String>, Value)>,
    }

    impl Http for Fake {
        fn post_json(&mut self, url: &str, auth: Option<&str>, body: &str) -> Result<Vec<u8>> {
            self.asked.push((url.to_string(), auth.map(str::to_string), serde_json::from_str(body).unwrap()));
            Ok(self.replies.remove(0).to_string().into_bytes())
        }
    }

    #[test]
    fn fetch_logs_in_reads_both_months_of_every_card_and_sums() {
        let mut http = Fake {
            replies: vec![
                json!({ "statusCode": 1, "result": { "calConnectToken": "TOKEN" } }),
                json!({ "statusCode": 1, "result": { "cards": [ { "cardUniqueId": "A" } ] } }),
                month("2026-12-10T00:00:00", vec![tx("2026-11-30T19:25:00", 28.8, 28.8, "5", 0, 0)]),
                month("2027-01-10T00:00:00", vec![]),
                json!({ "statusCode": 96, "result": null }),
            ],
            asked: Vec::new(),
        };
        let s = fetch(&mut http, "me", "secret", "uuid-1", TODAY).unwrap();
        assert_eq!(s, Spend { recent: 2_880, period: 2_880, installments: 0 });
        let urls: Vec<&str> = http.asked.iter().map(|a| a.0.as_str()).collect();
        assert_eq!(urls, [LOGIN_URL, CARDS_URL, CYCLE_URL, CYCLE_URL, PENDING_URL]);
        assert_eq!(http.asked[0].1, None);
        assert_eq!(http.asked[0].2["username"], "me");
        assert!(http.asked[1..].iter().all(|a| a.1.as_deref() == Some("CALAuthScheme TOKEN")));
        assert_eq!(http.asked[2].2, json!({ "cardUniqueId": "A", "month": "12", "year": "2026" }));
        assert_eq!(http.asked[3].2, json!({ "cardUniqueId": "A", "month": "1", "year": "2027" }));
    }

    #[test]
    fn a_failed_login_never_shows_the_password() {
        let mut http = Fake { replies: vec![json!({ "statusCode": 2, "title": "bad" })], asked: Vec::new() };
        let e = format!("{:#}", fetch(&mut http, "me", "secret", "u", TODAY).unwrap_err());
        assert!(e.contains("login") && !e.contains("secret"), "{e}");
    }
}
