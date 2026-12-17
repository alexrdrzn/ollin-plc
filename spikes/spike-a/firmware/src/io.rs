//! Direct GPIO access for the cycle (Spike A §2).
//!
//! The cycle writes the GPIO set/clear registers directly: a call to
//! `gpio_set_level` would add its own cost to every measurement edge.

use core::ptr::{read_volatile, write_volatile};

use esp_idf_svc::sys;

// ESP32-S3 TRM, GPIO matrix registers for GPIO0–31.
const GPIO_OUT_W1TS: *mut u32 = 0x6000_4008 as *mut u32;
const GPIO_OUT_W1TC: *mut u32 = 0x6000_400C as *mut u32;
const GPIO_IN: *const u32 = 0x6000_403C as *const u32;

/// Push buttons DI0–DI3 (to GND, internal pull-up): I0.0–I0.3.
pub const DI: [u32; 4] = [4, 5, 6, 7];
/// LEDs DO0–DO3: Q0.0–Q0.3.
pub const DO: [u32; 4] = [15, 16, 17, 18];
/// High while `ollin_run_task` executes.
pub const EXEC: u32 = 1;
/// Toggles at the start of every cycle.
pub const CYCLE: u32 = 2;

const fn mask(pins: &[u32]) -> u32 {
    let mut m = 0;
    let mut i = 0;
    while i < pins.len() {
        m |= 1 << pins[i];
        i += 1;
    }
    m
}

const DO_MASK: u32 = mask(&DO);
pub const EXEC_MASK: u32 = 1 << EXEC;
pub const CYCLE_MASK: u32 = 1 << CYCLE;

pub fn init() -> Result<(), sys::EspError> {
    let outputs = sys::gpio_config_t {
        pin_bit_mask: (DO_MASK | EXEC_MASK | CYCLE_MASK) as u64,
        mode: sys::gpio_mode_t_GPIO_MODE_OUTPUT,
        pull_up_en: sys::gpio_pullup_t_GPIO_PULLUP_DISABLE,
        pull_down_en: sys::gpio_pulldown_t_GPIO_PULLDOWN_DISABLE,
        intr_type: sys::gpio_int_type_t_GPIO_INTR_DISABLE,
    };
    let inputs = sys::gpio_config_t {
        pin_bit_mask: mask(&DI) as u64,
        mode: sys::gpio_mode_t_GPIO_MODE_INPUT,
        pull_up_en: sys::gpio_pullup_t_GPIO_PULLUP_ENABLE,
        pull_down_en: sys::gpio_pulldown_t_GPIO_PULLDOWN_DISABLE,
        intr_type: sys::gpio_int_type_t_GPIO_INTR_DISABLE,
    };
    sys::esp!(unsafe { sys::gpio_config(&outputs) })?;
    sys::esp!(unsafe { sys::gpio_config(&inputs) })?;
    clear(DO_MASK | EXEC_MASK | CYCLE_MASK);
    Ok(())
}

#[inline(always)]
pub fn set(mask: u32) {
    unsafe { write_volatile(GPIO_OUT_W1TS, mask) }
}

#[inline(always)]
pub fn clear(mask: u32) {
    unsafe { write_volatile(GPIO_OUT_W1TC, mask) }
}

/// I0.0–I0.3: a pressed button (pin low) reads as 1.
#[inline(always)]
pub fn read_di() -> u8 {
    let level = unsafe { read_volatile(GPIO_IN) };
    let mut v = 0;
    for (bit, pin) in DI.iter().enumerate() {
        if level & (1 << pin) == 0 {
            v |= 1 << bit;
        }
    }
    v
}

/// Q0.0–Q0.3 to the LEDs.
#[inline(always)]
pub fn write_do(q: u8) {
    let mut on = 0;
    for (bit, pin) in DO.iter().enumerate() {
        if q & (1 << bit) != 0 {
            on |= 1 << pin;
        }
    }
    set(on);
    clear(DO_MASK & !on);
}

/// Safe state (STOP): outputs off.
pub fn outputs_off() {
    clear(DO_MASK | EXEC_MASK);
}

/// CPU cycle counter of the current core.
#[inline(always)]
pub fn ccount() -> u32 {
    let r: u32;
    unsafe { core::arch::asm!("rsr.ccount {0}", out(reg) r, options(nomem, nostack)) };
    r
}

/// Monotonic time in µs.
#[inline(always)]
pub fn now_us() -> u64 {
    unsafe { sys::esp_timer_get_time() as u64 }
}
