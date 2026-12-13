//! Firmware-like size probe. One probe per feature set; see Cargo.toml.
#![no_std]
#![no_main]
#![allow(dead_code, static_mut_refs)]

extern crate alloc;

use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::hint::black_box;

// ---------------------------------------------------------------- allocator
const ARENA: usize = 32 * 1024;
struct Bump {
    arena: UnsafeCell<[u8; ARENA]>,
    next: UnsafeCell<usize>,
}
unsafe impl Sync for Bump {}
unsafe impl GlobalAlloc for Bump {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let next = &mut *self.next.get();
        let start = (*next + layout.align() - 1) & !(layout.align() - 1);
        let end = start + layout.size();
        if end > ARENA {
            return core::ptr::null_mut();
        }
        *next = end;
        (self.arena.get() as *mut u8).add(start)
    }
    unsafe fn dealloc(&self, _ptr: *mut u8, _layout: Layout) {}
}
#[global_allocator]
static HEAP: Bump = Bump {
    arena: UnsafeCell::new([0; ARENA]),
    next: UnsafeCell::new(0),
};

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}

// ---------------------------------------------------------------- data
static INPUT: &str =
    r#"{"device":"esp32-01","seq":1234,"temp":21.5,"ok":true,"mode":"auto"}"#;
static INPUT_INT: &str = r#"{"device":"esp32-01","seq":1234,"ok":true,"mode":"auto"}"#;

fn input() -> &'static str {
    black_box(INPUT)
}
fn input_int() -> &'static str {
    black_box(INPUT_INT)
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Telemetry<'a> {
    device: &'a str,
    seq: u64,
    temp: f64,
    ok: bool,
    mode: &'a str,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct TelemetryInt<'a> {
    device: &'a str,
    seq: u64,
    ok: bool,
    mode: &'a str,
}

/// Newtype structs, a common serde shape, and no `Decimal` anywhere: a program
/// that never names `Decimal` must not pay for it, and every newtype visitor
/// passes through the deserializer's newtype dispatch.
#[derive(serde::Serialize, serde::Deserialize)]
struct Seq(u64);

#[derive(serde::Serialize, serde::Deserialize)]
struct Dev<'a>(&'a str);

#[derive(serde::Serialize, serde::Deserialize)]
struct TelemetryNewtype<'a> {
    #[serde(borrow)]
    device: Dev<'a>,
    seq: Seq,
    ok: bool,
    mode: &'a str,
}

/// The same struct with a `Decimal` where `Telemetry` has an `f64`.
#[cfg(feature = "decimal_serde")]
#[derive(serde::Serialize, serde::Deserialize)]
struct Priced<'a> {
    device: &'a str,
    seq: u64,
    amount: blazingly_json::Decimal,
    ok: bool,
    mode: &'a str,
}

#[cfg(feature = "decimal_serde")]
static INPUT_DECIMAL: &str =
    r#"{"device":"esp32-01","seq":1234,"amount":21.50,"ok":true,"mode":"auto"}"#;

static DECIMAL_A: &str = "-1234567.8900";
static DECIMAL_B: &str = "0.0750";

fn sink<T>(value: T) {
    black_box(value);
}

// ---------------------------------------------------------------- probes
fn run() {
    #[cfg(feature = "empty")]
    {
        let v: alloc::vec::Vec<u8> = alloc::vec::Vec::with_capacity(black_box(16));
        sink(v);
    }

    // ---------------- blazingly-json
    // Decimal: parse a JSON number and print it back, in a stack buffer.
    #[cfg(feature = "decimal")]
    if let Ok(d) = blazingly_json::Decimal::from_json_number(black_box(DECIMAL_A).as_bytes()) {
        let text = d.to_text();
        sink((text.as_bytes(), d.scale()));
    }
    // Decimal arithmetic: add, a rounded product and quotient, a comparison.
    #[cfg(feature = "decimal_arith")]
    if let (Ok(a), Ok(b)) = (
        blazingly_json::Decimal::from_json_number(black_box(DECIMAL_A).as_bytes()),
        blazingly_json::Decimal::from_json_number(black_box(DECIMAL_B).as_bytes()),
    ) {
        use blazingly_json::RoundingMode;
        let sum = a.checked_add(b);
        let tax = a.checked_mul_round(b, 2, RoundingMode::HalfEven);
        let share = a.checked_div_round(b, 4, RoundingMode::HalfEven);
        sink((sum.map(|d| d.to_text()), tax.map(|d| d.to_text()), share.map(|d| d.to_text()), a < b));
    }
    // A struct with a Decimal field: parse the exact number and serialize it back.
    #[cfg(feature = "decimal_serde")]
    if let Ok(t) = blazingly_json::from_str::<Priced>(black_box(INPUT_DECIMAL)) {
        sink(blazingly_json::to_vec(&t).ok());
    }
    #[cfg(feature = "newtype")]
    if let Ok(t) = blazingly_json::from_str::<TelemetryNewtype>(input_int()) {
        sink(blazingly_json::to_vec(&t).ok());
    }
    #[cfg(feature = "typed")]
    if let Ok(t) = blazingly_json::from_str::<Telemetry>(input()) {
        sink(blazingly_json::to_vec(&t).ok());
    }
    #[cfg(feature = "parse_only")]
    if let Ok(t) = blazingly_json::from_str::<Telemetry>(input()) {
        sink((t.seq, t.temp, t.ok, t.device.len()));
    }
    #[cfg(feature = "typed_int")]
    if let Ok(t) = blazingly_json::from_str::<TelemetryInt>(input_int()) {
        sink(blazingly_json::to_vec(&t).ok());
    }
    #[cfg(feature = "value")]
    if let Ok(v) = blazingly_json::from_str::<blazingly_json::Value>(input()) {
        sink(v.get("seq").and_then(|x| x.as_u64()));
        sink(v.get("temp").and_then(|x| x.as_f64()));
        sink(v.get("device").and_then(|x| x.as_str()).map(str::len));
    }
    #[cfg(feature = "doc")]
    if let Ok(d) = blazingly_json::Document::parse(input()) {
        let r = d.root();
        sink(r.get("seq").and_then(|x| x.as_u64()));
        sink(r.get("temp").and_then(|x| x.as_f64()));
        sink(r.get("device").and_then(|x| x.as_str()).map(str::len));
    }
    #[cfg(feature = "ser")]
    {
        let t = Telemetry {
            device: black_box("esp32-01"),
            seq: black_box(1234),
            temp: black_box(21.5),
            ok: black_box(true),
            mode: black_box("auto"),
        };
        sink(blazingly_json::to_vec(&t).ok());
    }
}

#[cfg(any(
    feature = "complex_serde",
    feature = "complex_pair",
    feature = "complex_vec",
    feature = "complex_arith",
    feature = "complex_lenient",
))]
mod complex;

#[no_mangle]
pub extern "C" fn _start() -> ! {
    run();
    #[cfg(any(
        feature = "complex_serde",
        feature = "complex_pair",
        feature = "complex_vec",
        feature = "complex_arith",
        feature = "complex_lenient",
    ))]
    complex::run();
    loop {
        black_box(());
    }
}

