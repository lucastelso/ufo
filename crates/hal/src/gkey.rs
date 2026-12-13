//! The G key of the internal keyboard (ADR-013).
//!
//! udev maps its scancode to `KEY_PERFORMANCE`. ufod must never see anything else that is
//! typed, so [`open`] asks the kernel to drop every other event for this descriptor and refuses
//! to return one that is not filtered.

use std::fs::File;
use std::io;
use std::path::Path;

use rustix::fd::AsFd;
use rustix::fs::{Mode, OFlags};
use rustix::ioctl::{self, Setter, opcode};
use ufo_core::hal::HalError;

use crate::SysfsRoot;
use crate::sysfs::{list_dir, map_io_error, read_attr};

/// `KEY_PERFORMANCE` of `linux/input-event-codes.h`.
pub const KEY_PERFORMANCE: u16 = 0x2bd;

const EV_SYN: u16 = 0x00;
const EV_KEY: u16 = 0x01;
/// `BUS_I8042`, the bus of internal keyboards. External ones are left alone.
const BUS_I8042: &str = "0011";
const CLOCK_MONOTONIC: i32 = 1;

/// `struct input_event` on 64-bit machines: two 8-byte timestamps, type, code and value.
pub const EVENT_SIZE: usize = 24;

/// Event masks are bitmaps of 64-bit words; the last key code is `0x2ff`.
const KEY_WORDS: usize = 0x300 / 64;

/// `struct input_mask` of `linux/input.h`.
#[repr(C)]
struct InputMask {
    kind: u32,
    codes_size: u32,
    codes_ptr: u64,
}

/// Name of the event device (`event2`) of the internal keyboard, when it has a G key.
pub fn find(root: &SysfsRoot) -> Option<String> {
    let class = root.join("class/input");
    list_dir(&class).into_iter().find(|name| {
        let device = class.join(name).join("device");
        name.starts_with("event")
            && read_attr(&device.join("id/bustype")).is_ok_and(|bus| bus == BUS_I8042)
            && read_attr(&device.join("capabilities/key"))
                .is_ok_and(|keys| has_bit(&keys, KEY_PERFORMANCE))
    })
}

/// Whether `bit` is set in a capability bitmap: hexadecimal 64-bit words, the highest first,
/// without leading zeros.
fn has_bit(bitmap: &str, bit: u16) -> bool {
    bitmap
        .split_whitespace()
        .rev()
        .nth(usize::from(bit / 64))
        .and_then(|word| u64::from_str_radix(word, 16).ok())
        .is_some_and(|word| word & (1 << (bit % 64)) != 0)
}

/// Opens the G key below `dev` (`/dev/input`): a non-blocking descriptor on which the kernel
/// delivers nothing but that key.
pub fn open(root: &SysfsRoot, dev: &Path) -> Result<File, HalError> {
    let name =
        find(root).ok_or_else(|| HalError::NotFound("a keyboard with a G key".to_owned()))?;
    let path = dev.join(name);
    let failed = |error: rustix::io::Errno| map_io_error(&path, &io::Error::from(error));
    let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOCTTY;
    let device = rustix::fs::open(&path, flags, Mode::empty()).map_err(failed)?;
    only_the_g_key(&device).map_err(failed)?;
    Ok(File::from(device))
}

/// Makes the kernel drop every event but the G key, including the ones queued since `device`
/// was opened.
fn only_the_g_key(device: impl AsFd) -> rustix::io::Result<()> {
    let mut keys = [0_u64; KEY_WORDS];
    keys[usize::from(KEY_PERFORMANCE / 64)] = 1 << (KEY_PERFORMANCE % 64);
    set_mask(&device, EV_KEY, &keys)?;
    // The mask of EV_SYN selects event types. Scancodes travel as EV_MSC, so they go too.
    set_mask(&device, EV_SYN, &[1 << EV_KEY])?;
    flush(&device)
}

fn set_mask(device: impl AsFd, kind: u16, codes: &[u64]) -> rustix::io::Result<()> {
    const EVIOCSMASK: ioctl::Opcode = opcode::write::<InputMask>(b'E', 0x93);
    let mask = InputMask {
        kind: u32::from(kind),
        codes_size: u32::try_from(size_of_val(codes)).map_err(|_| rustix::io::Errno::INVAL)?,
        codes_ptr: codes.as_ptr().expose_provenance() as u64,
    };
    // SAFETY: EVIOCSMASK reads one `struct input_mask`, laid out as `InputMask`, and
    // `codes_size` bytes at `codes_ptr`, which `codes` keeps alive during the call.
    #[allow(unsafe_code)]
    unsafe {
        ioctl::ioctl(device, Setter::<EVIOCSMASK, InputMask>::new(mask))
    }
}

/// Changing the clock of the timestamps is the one request that empties the event queue.
fn flush(device: impl AsFd) -> rustix::io::Result<()> {
    const EVIOCSCLOCKID: ioctl::Opcode = opcode::write::<i32>(b'E', 0xa0);
    // SAFETY: EVIOCSCLOCKID reads one `int`.
    #[allow(unsafe_code)]
    unsafe {
        ioctl::ioctl(device, Setter::<EVIOCSCLOCKID, i32>::new(CLOCK_MONOTONIC))
    }
}

/// Whether `events`, as read from the device, holds a press of the G key. Releases and
/// auto-repeat do not count.
pub fn pressed(events: &[u8]) -> bool {
    events.as_chunks::<EVENT_SIZE>().0.iter().any(|event| {
        let field = |at: usize| u16::from_ne_bytes([event[at], event[at + 1]]);
        let value = i32::from_ne_bytes([event[20], event[21], event[22], event[23]]);
        field(16) == EV_KEY && field(18) == KEY_PERFORMANCE && value == 1
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::SysfsFixture;

    /// Keys of the G15 5530 keyboard, as the kernel prints them.
    const G15_KEYS: &str = "2000000000000000 0 40000 0 0 0 0 11100f02902007 f780307cfb10f001 \
                            feffffdfffcfffff fffffffffffffffe";
    const PLAIN_KEYS: &str = "40000 0 0 0 0 11100f02902007 f780307cfb10f001 feffffdfffcfffff \
                              fffffffffffffffe";

    fn keyboard(fixture: &SysfsFixture, event: &str, bus: &str, keys: &str) {
        let device = format!("class/input/{event}/device");
        fixture.write(&format!("{device}/id/bustype"), bus).unwrap();
        fixture
            .write(&format!("{device}/capabilities/key"), keys)
            .unwrap();
    }

    fn event(kind: u16, code: u16, value: i32) -> Vec<u8> {
        let mut bytes = vec![0; 16];
        bytes.extend(kind.to_ne_bytes());
        bytes.extend(code.to_ne_bytes());
        bytes.extend(value.to_ne_bytes());
        bytes
    }

    #[test]
    fn the_internal_keyboard_is_found_by_its_bus_and_key() {
        let fixture = SysfsFixture::empty().unwrap();
        assert_eq!(find(&fixture.root()), None);
        keyboard(&fixture, "event1", "0003", G15_KEYS);
        keyboard(&fixture, "event2", BUS_I8042, PLAIN_KEYS);
        assert_eq!(
            find(&fixture.root()),
            None,
            "neither a USB keyboard nor one without the key"
        );
        keyboard(&fixture, "event7", BUS_I8042, G15_KEYS);
        assert_eq!(find(&fixture.root()).as_deref(), Some("event7"));
    }

    #[test]
    fn a_device_that_cannot_be_filtered_is_refused() {
        let fixture = SysfsFixture::empty().unwrap();
        keyboard(&fixture, "event2", BUS_I8042, G15_KEYS);
        fixture.write("dev/event2", "not an input device").unwrap();
        assert!(open(&fixture.root(), &fixture.path("dev")).is_err());
        assert!(matches!(
            open(&fixture.root(), &fixture.path("elsewhere")),
            Err(HalError::NotFound(_))
        ));
    }

    #[test]
    fn only_a_press_of_the_g_key_counts() {
        assert!(pressed(&event(EV_KEY, KEY_PERFORMANCE, 1)));
        for (kind, code, value) in [
            (EV_KEY, KEY_PERFORMANCE, 0),
            (EV_KEY, KEY_PERFORMANCE, 2),
            (EV_KEY, 30, 1),
            (EV_SYN, 0, 0),
        ] {
            assert!(!pressed(&event(kind, code, value)));
        }
        let mut both = event(EV_KEY, KEY_PERFORMANCE, 0);
        both.extend(event(EV_KEY, KEY_PERFORMANCE, 1));
        assert!(pressed(&both));
        assert!(!pressed(&both[..EVENT_SIZE + 5]), "an incomplete event");
    }
}
