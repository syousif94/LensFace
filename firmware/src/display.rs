//! CO5300 466×466 AMOLED over QSPI, driven through ESP-IDF's `esp_lcd` SPI panel IO.
//!
//! Framing (same as Espressif's esp_lcd_co5300/sh8601 components and M5GFX's Panel_AMOLED):
//! * register write: 32-bit "command" `0x02 00 <reg> 00` on one line, then parameters on one line
//! * pixel write:    32-bit "command" `0x32 00 2C 00`, then RGB565 data on four lines
//!
//! Pins (StopWatch): CS G39, SCLK G40, D0 G41, D1 G42, D2 G46, D3 G45. The panel's columns start at
//! offset 6. The window's x start and width must be even.

use anyhow::{bail, Result};
use esp_idf_svc::hal::delay::FreeRtos;
use esp_idf_svc::sys::*;
use face_core::Frame;

pub const W: usize = 466;
pub const H: usize = 466;
const X_OFF: u16 = 6;
const CHUNK_ROWS: usize = 16;
const CHUNK_BYTES: usize = W * 2 * CHUNK_ROWS;

const PIN_CS: i32 = 39;
const PIN_SCLK: i32 = 40;
const PIN_D0: i32 = 41;
const PIN_D1: i32 = 42;
const PIN_D2: i32 = 46;
const PIN_D3: i32 = 45;

pub struct Display {
    io: esp_lcd_panel_io_handle_t,
    bufs: [*mut u8; 2],
    brightness: u8,
}

// The handle and DMA buffers are only touched from the render thread that owns the Display.
unsafe impl Send for Display {}

fn esp(code: esp_err_t, what: &str) -> Result<()> {
    if code != ESP_OK {
        bail!("{what} failed: {code}");
    }
    Ok(())
}

impl Display {
    pub fn new() -> Result<Self> {
        unsafe {
            let mut bus: spi_bus_config_t = Default::default();
            bus.sclk_io_num = PIN_SCLK;
            bus.__bindgen_anon_1.data0_io_num = PIN_D0;
            bus.__bindgen_anon_2.data1_io_num = PIN_D1;
            bus.__bindgen_anon_3.data2_io_num = PIN_D2;
            bus.__bindgen_anon_4.data3_io_num = PIN_D3;
            bus.data4_io_num = -1;
            bus.data5_io_num = -1;
            bus.data6_io_num = -1;
            bus.data7_io_num = -1;
            bus.max_transfer_sz = (CHUNK_BYTES + 16) as _;
            esp(
                spi_bus_initialize(spi_host_device_t_SPI2_HOST, &bus, spi_common_dma_t_SPI_DMA_CH_AUTO),
                "spi_bus_initialize",
            )?;

            let mut cfg: esp_lcd_panel_io_spi_config_t = Default::default();
            cfg.cs_gpio_num = PIN_CS;
            cfg.dc_gpio_num = -1;
            cfg.spi_mode = 0;
            cfg.pclk_hz = 80 * 1000 * 1000; // as the factory firmware; drop to 40 MHz if you see noise
            cfg.trans_queue_depth = 4;
            cfg.lcd_cmd_bits = 32;
            cfg.lcd_param_bits = 8;
            cfg.flags.set_quad_mode(1);
            let mut io: esp_lcd_panel_io_handle_t = core::ptr::null_mut();
            esp(esp_lcd_new_panel_io_spi(spi_host_device_t_SPI2_HOST as _, &cfg, &mut io), "esp_lcd_new_panel_io_spi")?;

            let mut bufs = [core::ptr::null_mut::<u8>(); 2];
            for b in bufs.iter_mut() {
                *b = heap_caps_malloc(CHUNK_BYTES, MALLOC_CAP_DMA | MALLOC_CAP_INTERNAL) as *mut u8;
                if b.is_null() {
                    bail!("no internal DMA memory for display buffers");
                }
            }

            let mut d = Display { io, bufs, brightness: 0 };
            d.init_panel()?;
            Ok(d)
        }
    }

    fn cmd(&self, reg: u8, params: &[u8]) -> Result<()> {
        let c = ((0x02u32 << 24) | ((reg as u32) << 8)) as i32;
        let (p, n) = if params.is_empty() {
            (core::ptr::null(), 0)
        } else {
            (params.as_ptr() as *const core::ffi::c_void, params.len())
        };
        esp(unsafe { esp_lcd_panel_io_tx_param(self.io, c, p, n) }, "lcd tx_param")
    }

    fn init_panel(&mut self) -> Result<()> {
        // Sequence from the StopWatch factory firmware (Panel_CO5300::getInitCommands) + 16-bit colour.
        self.cmd(0x11, &[])?; // sleep out
        FreeRtos::delay_ms(150);
        self.cmd(0xC4, &[0x80])?;
        self.cmd(0x35, &[0x80])?; // tearing effect line on
        self.cmd(0x44, &[0x01, 0xD2])?; // TE scanline = 466
        self.cmd(0x53, &[0x20])?; // brightness control on
        self.cmd(0x3A, &[0x55])?; // RGB565
        self.cmd(0x20, &[])?; // inversion off
        self.cmd(0x36, &[0x00])?; // MADCTL
        self.cmd(0x51, &[0x00])?; // start dark, raise after the first frame
        self.cmd(0x29, &[])?; // display on
        FreeRtos::delay_ms(20);
        let xs = X_OFF;
        let xe = X_OFF + W as u16 - 1;
        self.cmd(0x2A, &[(xs >> 8) as u8, xs as u8, (xe >> 8) as u8, xe as u8])?;
        Ok(())
    }

    /// Panel off and in sleep mode; draws only microamps until [`wake`](Self::wake).
    pub fn sleep(&mut self) -> Result<()> {
        self.set_brightness(0)?;
        self.cmd(0x28, &[])?; // display off
        self.cmd(0x10, &[]) // sleep in
    }

    /// First half of waking: the panel needs 150 ms after this before [`wake_finish`](Self::wake_finish).
    pub fn wake_start(&mut self) -> Result<()> {
        self.cmd(0x11, &[]) // sleep out
    }

    /// Stays dark until the brightness is set again, so the first frame can be drawn unseen.
    pub fn wake_finish(&mut self) -> Result<()> {
        self.cmd(0x29, &[]) // display on
    }

    pub fn set_brightness(&mut self, level: u8) -> Result<()> {
        if level != self.brightness {
            self.brightness = level;
            self.cmd(0x51, &[level])?;
        }
        Ok(())
    }

    /// Push rows `y0..=y1` of the frame. Rows are converted to RGB565 into one DMA buffer while the
    /// previous chunk is still being sent from the other (tx_param waits for queued colour writes).
    pub fn flush(&mut self, frame: &Frame, (y0, y1): (usize, usize)) -> Result<()> {
        let y1 = y1.min(H - 1);
        let mut y = y0;
        let mut k = 0;
        while y <= y1 {
            let n = CHUNK_ROWS.min(y1 + 1 - y);
            let buf = unsafe { core::slice::from_raw_parts_mut(self.bufs[k], n * W * 2) };
            for r in 0..n {
                frame.row_rgb565_be(y + r, &mut buf[r * W * 2..(r + 1) * W * 2]);
            }
            let ye = (y + n - 1) as u16;
            self.cmd(0x2B, &[(y >> 8) as u8, y as u8, (ye >> 8) as u8, ye as u8])?;
            let c = ((0x32u32 << 24) | (0x2Cu32 << 8)) as i32;
            esp(
                unsafe { esp_lcd_panel_io_tx_color(self.io, c, buf.as_ptr() as *const _, buf.len()) },
                "lcd tx_color",
            )?;
            y += n;
            k ^= 1;
        }
        Ok(())
    }
}
