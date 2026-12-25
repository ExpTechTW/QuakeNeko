//! Bounds-checked fixed-width reads with a runtime byte order.

fn arr<const N: usize>(buf: &[u8], off: usize) -> Option<[u8; N]> {
    let end = off.checked_add(N)?;
    buf.get(off..end)?.try_into().ok()
}

pub(crate) fn u16_at(buf: &[u8], off: usize, big: bool) -> Option<u16> {
    let a = arr::<2>(buf, off)?;
    Some(if big {
        u16::from_be_bytes(a)
    } else {
        u16::from_le_bytes(a)
    })
}

pub(crate) fn i16_at(buf: &[u8], off: usize, big: bool) -> Option<i16> {
    u16_at(buf, off, big).map(|v| v as i16)
}

pub(crate) fn u32_at(buf: &[u8], off: usize, big: bool) -> Option<u32> {
    let a = arr::<4>(buf, off)?;
    Some(if big {
        u32::from_be_bytes(a)
    } else {
        u32::from_le_bytes(a)
    })
}

pub(crate) fn i32_at(buf: &[u8], off: usize, big: bool) -> Option<i32> {
    u32_at(buf, off, big).map(|v| v as i32)
}

pub(crate) fn f32_at(buf: &[u8], off: usize, big: bool) -> Option<f32> {
    u32_at(buf, off, big).map(f32::from_bits)
}

pub(crate) fn u64_at(buf: &[u8], off: usize, big: bool) -> Option<u64> {
    let a = arr::<8>(buf, off)?;
    Some(if big {
        u64::from_be_bytes(a)
    } else {
        u64::from_le_bytes(a)
    })
}

pub(crate) fn f64_at(buf: &[u8], off: usize, big: bool) -> Option<f64> {
    u64_at(buf, off, big).map(f64::from_bits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_both_orders_and_bounds() {
        let b = [0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08];
        assert_eq!(u16_at(&b, 0, true), Some(0x0102));
        assert_eq!(u16_at(&b, 0, false), Some(0x0201));
        assert_eq!(u32_at(&b, 4, true), Some(0x05060708));
        assert_eq!(u32_at(&b, 4, false), Some(0x08070605));
        assert_eq!(u64_at(&b, 0, true), Some(0x0102030405060708));
        assert_eq!(u32_at(&b, 5, true), None);
        assert_eq!(u16_at(&b, usize::MAX, true), None);
        assert_eq!(i16_at(&[0xff, 0xfe], 0, true), Some(-2));
        assert_eq!(i32_at(&[0xff, 0xff, 0xff, 0xfe], 0, true), Some(-2));
        assert_eq!(f32_at(&1.5f32.to_le_bytes(), 0, false), Some(1.5));
        assert_eq!(f64_at(&(-2.25f64).to_be_bytes(), 0, true), Some(-2.25));
    }
}
