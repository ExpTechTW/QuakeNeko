//! Serde helpers for `f64` fields that use NaN for "undetermined".
//!
//! JSON has no NaN: `serde_json` writes NaN (and ±∞) as `null` and then
//! refuses to read `null` back into an `f64`. Fields marked
//! `#[serde(with = "crate::serde_nan")]` write non-finite values as `null`
//! and read `null` (or a missing field, with `#[serde(default = ...)]`) as NaN,
//! so documents round-trip.

use serde::{Deserialize, Deserializer, Serializer};

/// Writes finite values as numbers and non-finite ones as `null`.
pub fn serialize<S: Serializer>(v: &f64, s: S) -> Result<S::Ok, S::Error> {
    if v.is_finite() {
        s.serialize_f64(*v)
    } else {
        s.serialize_none()
    }
}

/// Reads a number, or `null` as NaN.
pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    Ok(Option::<f64>::deserialize(d)?.unwrap_or(f64::NAN))
}

/// `NaN`, for `#[serde(default = "crate::serde_nan::nan")]`.
pub fn nan() -> f64 {
    f64::NAN
}

#[cfg(test)]
mod tests {
    use serde::{Deserialize, Serialize};

    #[derive(Serialize, Deserialize, Debug)]
    struct T {
        #[serde(with = "super", default = "super::nan")]
        x: f64,
    }

    #[test]
    fn nan_and_infinities_round_trip_as_null() {
        for v in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let s = serde_json::to_string(&T { x: v }).unwrap();
            assert_eq!(s, r#"{"x":null}"#);
            assert!(serde_json::from_str::<T>(&s).unwrap().x.is_nan());
        }
    }

    #[test]
    fn finite_values_and_missing_fields() {
        let s = serde_json::to_string(&T { x: -1.25 }).unwrap();
        assert_eq!(s, r#"{"x":-1.25}"#);
        assert_eq!(serde_json::from_str::<T>(&s).unwrap().x, -1.25);
        assert!(serde_json::from_str::<T>("{}").unwrap().x.is_nan());
        assert!(serde_json::from_str::<T>(r#"{"x":"a"}"#).is_err());
    }
}
