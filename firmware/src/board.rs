//! Buzzer (GPIO45, LEDC), status LED (GPIO6, active low; blinks while Wi-Fi
//! is on), battery (ADC1 GPIO1, enabled by GPIO21, divider x2), and the SD
//! card kept off the panel's SPI bus.

use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use anyhow::Result;
use esp_idf_svc::eventloop::EspSystemEventLoop;
use esp_idf_svc::hal::delay::FreeRtos;
use esp_idf_svc::hal::gpio::{Output, OutputPin, PinDriver};
use esp_idf_svc::sys;
use esp_idf_svc::wifi::WifiEvent;
use frogterm_core::app::Led;
use frogterm_core::beep::Tone;

const BUZZER_GPIO: i32 = 45;
/// Status LED, active low; an RTC pin, so its level can be held in deep sleep.
const LED_GPIO: i32 = 6;
/// Half a blink: the LED is lit this long, then dark this long.
const BLINK: Duration = Duration::from_millis(250);

struct LedState {
    /// On (busy) or off (ready), as set; shown whenever Wi-Fi is off, and
    /// kept for the deep-sleep hold.
    on: bool,
    /// Wi-Fi started as a station / as an access point: the LED blinks.
    sta: bool,
    ap: bool,
}

impl LedState {
    fn blinking(&self) -> bool {
        self.sta || self.ap
    }
}

/// One lock for everything that drives the LED, so the blinker never undoes
/// a level set at the same moment.
static LED: Mutex<LedState> = Mutex::new(LedState { on: false, sta: false, ap: false });

fn led_state() -> MutexGuard<'static, LedState> {
    LED.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct Board<'d> {
    battery_enable: PinDriver<'d, Output>,
    _sd_power: PinDriver<'d, Output>,
    _sd_cs: PinDriver<'d, Output>,
}

impl<'d> Board<'d> {
    /// Also takes over the LED from its deep-sleep hold.
    pub fn new(battery_enable: impl OutputPin + 'd, sd_power: impl OutputPin + 'd, sd_cs: impl OutputPin + 'd) -> Result<Self> {
        let mut sd_power = PinDriver::output(sd_power)?;
        sd_power.set_low()?;
        let mut sd_cs = PinDriver::output(sd_cs)?;
        sd_cs.set_high()?;
        drive_led(led_state().on, false);
        Ok(Self { battery_enable: PinDriver::output(battery_enable)?, _sd_power: sd_power, _sd_cs: sd_cs })
    }

    pub fn beep(&mut self, tones: &[Tone]) {
        play(tones);
    }

    /// Battery voltage in mV (average of 8 calibrated readings), `None` on ADC errors.
    pub fn battery_mv(&mut self) -> Option<u32> {
        self.battery_enable.set_high().ok()?;
        FreeRtos::delay_ms(10);
        let mv = read_adc1_ch0_mv();
        let _ = self.battery_enable.set_low();
        mv.map(|v| v * 2)
    }
}

/// The only raw access to the LED pin: releases its deep-sleep hold, drives
/// it (active low) and, with `hold`, latches that level for deep sleep.
fn drive_led(lit: bool, hold: bool) {
    // SAFETY: plain register writes on GPIO6, which nothing else uses
    unsafe {
        sys::gpio_hold_dis(LED_GPIO);
        sys::gpio_set_direction(LED_GPIO, sys::gpio_mode_t_GPIO_MODE_OUTPUT);
        sys::gpio_set_level(LED_GPIO, u32::from(!lit));
        if hold {
            sys::gpio_hold_en(LED_GPIO);
        }
    }
}

/// On (busy) or off (ready), shown at once unless Wi-Fi is on (then after
/// it); works before `Board::new` too.
pub fn set_led(led: Led) {
    let mut s = led_state();
    s.on = led == Led::On;
    if !s.blinking() {
        drive_led(s.on, false);
    }
}

/// Before deep sleep: latch the LED (on stays on, anything else off) so it
/// keeps its state while the chip sleeps; no more blinking.
pub fn hold_led_for_sleep() {
    let mut s = led_state();
    (s.sta, s.ap) = (false, false);
    drive_led(s.on, true);
}

/// The LED blinks while Wi-Fi (station or access point) is started, then
/// shows its set state again. Call once per wake.
pub fn blink_while_wifi_on(sysloop: &EspSystemEventLoop) -> Result<()> {
    let subscription = sysloop.subscribe::<WifiEvent, _>(|event| {
        let mut s = led_state();
        let was = s.blinking();
        match event {
            WifiEvent::StaStarted => s.sta = true,
            WifiEvent::StaStopped => s.sta = false,
            WifiEvent::ApStarted => s.ap = true,
            WifiEvent::ApStopped => s.ap = false,
            _ => return,
        }
        if was && !s.blinking() {
            drive_led(s.on, false);
        }
    })?;
    // kept for the whole wake
    std::mem::forget(subscription);
    crate::spawn_with_internal_stack("blink", 2048, || {
        let mut lit = false;
        loop {
            {
                let s = led_state();
                if s.blinking() {
                    lit = !lit;
                    drive_led(lit, false);
                }
            }
            std::thread::sleep(BLINK);
        }
    })?;
    Ok(())
}

/// Plays `tones` without needing the `Board` (e.g. from the button thread).
pub fn play(tones: &[Tone]) {
    for t in tones {
        if t.hz > 0 {
            tone_on(t.hz);
        }
        FreeRtos::delay_ms(t.ms);
        tone_off();
    }
}

fn tone_on(hz: u32) {
    unsafe {
        let timer = sys::ledc_timer_config_t {
            speed_mode: sys::ledc_mode_t_LEDC_LOW_SPEED_MODE,
            duty_resolution: sys::ledc_timer_bit_t_LEDC_TIMER_10_BIT,
            timer_num: sys::ledc_timer_t_LEDC_TIMER_0,
            freq_hz: hz,
            clk_cfg: sys::soc_periph_ledc_clk_src_legacy_t_LEDC_AUTO_CLK,
            ..Default::default()
        };
        sys::ledc_timer_config(&timer);
        let channel = sys::ledc_channel_config_t {
            gpio_num: BUZZER_GPIO,
            speed_mode: sys::ledc_mode_t_LEDC_LOW_SPEED_MODE,
            channel: sys::ledc_channel_t_LEDC_CHANNEL_0,
            timer_sel: sys::ledc_timer_t_LEDC_TIMER_0,
            duty: 512, // 50 % of 10 bits
            hpoint: 0,
            ..Default::default()
        };
        sys::ledc_channel_config(&channel);
    }
}

fn tone_off() {
    unsafe {
        sys::ledc_stop(sys::ledc_mode_t_LEDC_LOW_SPEED_MODE, sys::ledc_channel_t_LEDC_CHANNEL_0, 0);
    }
}

fn read_adc1_ch0_mv() -> Option<u32> {
    unsafe {
        let mut unit: sys::adc_oneshot_unit_handle_t = std::ptr::null_mut();
        let unit_cfg = sys::adc_oneshot_unit_init_cfg_t { unit_id: sys::adc_unit_t_ADC_UNIT_1, ..Default::default() };
        if sys::adc_oneshot_new_unit(&unit_cfg, &mut unit) != sys::ESP_OK {
            return None;
        }
        let chan_cfg =
            sys::adc_oneshot_chan_cfg_t { atten: sys::adc_atten_t_ADC_ATTEN_DB_12, bitwidth: sys::adc_bitwidth_t_ADC_BITWIDTH_DEFAULT };
        sys::adc_oneshot_config_channel(unit, sys::adc_channel_t_ADC_CHANNEL_0, &chan_cfg);
        let mut cali: sys::adc_cali_handle_t = std::ptr::null_mut();
        let cali_cfg = sys::adc_cali_curve_fitting_config_t {
            unit_id: sys::adc_unit_t_ADC_UNIT_1,
            chan: sys::adc_channel_t_ADC_CHANNEL_0,
            atten: sys::adc_atten_t_ADC_ATTEN_DB_12,
            bitwidth: sys::adc_bitwidth_t_ADC_BITWIDTH_DEFAULT,
        };
        let calibrated = sys::adc_cali_create_scheme_curve_fitting(&cali_cfg, &mut cali) == sys::ESP_OK;
        let mut sum = 0u32;
        let mut n = 0u32;
        for _ in 0..8 {
            let mut raw = 0i32;
            if sys::adc_oneshot_read(unit, sys::adc_channel_t_ADC_CHANNEL_0, &mut raw) != sys::ESP_OK {
                continue;
            }
            let mut mv = 0i32;
            if calibrated && sys::adc_cali_raw_to_voltage(cali, raw, &mut mv) == sys::ESP_OK {
                sum += mv.max(0) as u32;
            } else {
                sum += (raw.max(0) as u32) * 3100 / 4095; // rough, uncalibrated
            }
            n += 1;
        }
        if calibrated {
            sys::adc_cali_delete_scheme_curve_fitting(cali);
        }
        sys::adc_oneshot_del_unit(unit);
        (n > 0).then(|| sum / n)
    }
}
