//! Touch (CST820 at 0x15 on the system I2C bus) and the two top buttons (A = G2, B = G1, active low).
//! Register use follows the StopWatch factory firmware's `cst820.cpp` / `hal_button.cpp`.

use embedded_hal::i2c::{ErrorType, I2c, Operation};
use esp_idf_svc::hal::gpio::{Input, InputPin, InterruptType, PinDriver, Pull};
use esp_idf_svc::hal::task::notification::Notifier;
use esp_idf_svc::hal::i2c::{I2cDriver, I2cError};
use log::{info, warn};
use std::cell::RefCell;
use std::num::NonZeroU32;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// The system I2C bus, shared by the IMU and the touch controller on the render thread.
#[derive(Clone)]
pub struct Bus(pub Rc<RefCell<I2cDriver<'static>>>);

impl ErrorType for Bus {
    type Error = I2cError;
}

impl I2c for Bus {
    fn transaction(&mut self, address: u8, operations: &mut [Operation<'_>]) -> Result<(), Self::Error> {
        I2c::transaction(&mut *self.0.borrow_mut(), address, operations)
    }
}

const TOUCH_ADDR: u8 = 0x15;
const REG_STATUS: u8 = 0x00;
const REG_CHIP_ID: u8 = 0xA7;
const REG_DIS_AUTOSLEEP: u8 = 0xFE;
const REG_SLEEP: u8 = 0xE5;

#[derive(Clone, Copy, Debug, Default)]
pub struct TouchPoint {
    pub down: bool,
    pub x: u16,
    pub y: u16,
}

pub struct Touch {
    bus: Bus,
    pub last: TouchPoint,
    pub errors: u32,
}

impl Touch {
    pub fn new(mut bus: Bus) -> Self {
        let mut id = [0u8];
        match bus.write_read(TOUCH_ADDR, &[REG_CHIP_ID], &mut id) {
            Ok(()) => info!("touch CST820 chip id {:#04x}", id[0]),
            Err(e) => warn!("touch controller not answering: {e:?}"),
        }
        // CST8xx parts stop answering I2C while asleep; keep it awake (ignored if unsupported)
        let _ = bus.write(TOUCH_ADDR, &[REG_DIS_AUTOSLEEP, 0x01]);
        Self { bus, last: TouchPoint::default(), errors: 0 }
    }

    /// Stop scanning for touches until [`wake`](Self::wake).
    pub fn sleep(&mut self) {
        let _ = self.bus.write(TOUCH_ADDR, &[REG_SLEEP, 0x03]);
        self.last = TouchPoint::default();
    }

    /// Call after the controller's reset line was pulsed, which is what ends its sleep.
    pub fn wake(&mut self) {
        let mut id = [0u8];
        if let Err(e) = self.bus.write_read(TOUCH_ADDR, &[REG_CHIP_ID], &mut id) {
            warn!("touch controller didn't wake: {e:?}");
        }
        let _ = self.bus.write(TOUCH_ADDR, &[REG_DIS_AUTOSLEEP, 0x01]);
    }

    /// Read the current touch state (a failed read counts as "not touching").
    pub fn poll(&mut self) -> TouchPoint {
        let mut b = [0u8; 7];
        let p = match self.bus.write_read(TOUCH_ADDR, &[REG_STATUS], &mut b) {
            Ok(()) => {
                let event = (b[3] & 0xC0) >> 6;
                TouchPoint {
                    down: b[2] > 0 && (event == 0 || event == 2),
                    x: ((b[3] as u16 & 0x0F) << 8) | b[4] as u16,
                    y: ((b[5] as u16 & 0x0F) << 8) | b[6] as u16,
                }
            }
            Err(_) => {
                self.errors += 1;
                TouchPoint { down: false, ..self.last }
            }
        };
        self.last = p;
        p
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BtnEv {
    None,
    ClickA,
    ClickB,
    /// Left held alone for [`HOLD`].
    HoldA,
    /// Both held together for [`BOTH_HOLD`].
    BothHeld,
}

const HOLD: Duration = Duration::from_millis(800);
const BOTH_HOLD: Duration = Duration::from_secs(2);

#[derive(Default)]
struct Key {
    since: Option<Instant>,
    held: bool,
}

pub struct Buttons {
    a: PinDriver<'static, Input>,
    b: PinDriver<'static, Input>,
    ka: Key,
    kb: Key,
    /// Both went down during this press; single-button events are suppressed until all are up.
    combo: bool,
    both_since: Option<Instant>,
    both_fired: bool,
}

impl Buttons {
    pub fn new(a: impl InputPin + 'static, b: impl InputPin + 'static) -> anyhow::Result<Self> {
        let a = PinDriver::input(a, Pull::Up)?;
        let b = PinDriver::input(b, Pull::Up)?;
        Ok(Self { a, b, ka: Key::default(), kb: Key::default(), combo: false, both_since: None, both_fired: false })
    }

    /// Have a press of either button wake the dozing chip and notify the render thread through
    /// `wake`. Call once, on that thread; [`watch`](Self::watch) arms it for one press.
    pub fn on_press(&mut self, wake: std::sync::Arc<Notifier>) -> anyhow::Result<()> {
        use esp_idf_svc::sys::{esp, esp_sleep_enable_gpio_wakeup, gpio_int_type_t_GPIO_INTR_LOW_LEVEL, gpio_wakeup_enable};
        for pin in [&mut self.a, &mut self.b] {
            pin.set_interrupt_type(InterruptType::LowLevel)?;
            let wake = wake.clone();
            // SAFETY: the callback only notifies a task, and the render thread never ends
            unsafe {
                pin.subscribe(move || {
                    wake.notify_and_yield(NonZeroU32::MIN);
                })?;
                esp!(gpio_wakeup_enable(pin.pin() as _, gpio_int_type_t_GPIO_INTR_LOW_LEVEL))?;
            }
        }
        esp!(unsafe { esp_sleep_enable_gpio_wakeup() })?;
        Ok(())
    }

    /// Arm the notification for the next press; the driver disarms it each time it fires.
    pub fn watch(&mut self) {
        for pin in [&mut self.a, &mut self.b] {
            if let Err(e) = pin.enable_interrupt() {
                warn!("button interrupt: {e}");
            }
        }
    }

    /// Ignore the press in progress: no click or hold comes from it.
    pub fn swallow(&mut self) {
        self.combo = true;
    }

    pub fn state(&self) -> (bool, bool) {
        (self.a.is_low(), self.b.is_low())
    }

    pub fn poll(&mut self) -> BtnEv {
        let (a, b) = self.state();
        let mut ev = BtnEv::None;
        if a && b {
            self.combo = true;
            let since = *self.both_since.get_or_insert_with(Instant::now);
            if !self.both_fired && since.elapsed() >= BOTH_HOLD {
                self.both_fired = true;
                ev = BtnEv::BothHeld;
            }
        }
        for (down, k, click, hold) in [(a, &mut self.ka, BtnEv::ClickA, Some(BtnEv::HoldA)), (b, &mut self.kb, BtnEv::ClickB, None)] {
            if down {
                let since = *k.since.get_or_insert_with(Instant::now);
                if let Some(hold) = hold.filter(|_| !self.combo && !k.held && since.elapsed() >= HOLD) {
                    k.held = true;
                    ev = hold;
                }
            } else if let Some(since) = k.since.take() {
                if !self.combo && !k.held {
                    // a hold that ended between two looks at the button is still a hold
                    ev = hold.filter(|_| since.elapsed() >= HOLD).unwrap_or(click);
                }
                k.held = false;
            }
        }
        if !a && !b {
            self.combo = false;
            self.both_since = None;
            self.both_fired = false;
        }
        ev
    }
}
