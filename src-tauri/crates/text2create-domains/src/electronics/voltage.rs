//! Exact comparison of voltages, which the Project IR stores as decimal
//! strings (`3.3`), never as floating-point numbers.

use std::fmt;

use text2create_ir::scalar::Decimal;

/// A voltage in nanovolts. Every IR decimal fits: at most 12 integer and 9
/// fractional digits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Voltage(i128);

impl Voltage {
    /// The voltage of a decimal number of volts.
    pub fn of(volts: &Decimal) -> Self {
        let text = volts.as_str();
        let (negative, digits) = match text.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, text),
        };
        let (int, frac) = digits.split_once('.').unwrap_or((digits, ""));
        let mut nano: i128 = int.parse::<i128>().unwrap_or(0) * 1_000_000_000;
        let mut scale = 100_000_000;
        for digit in frac.bytes() {
            nano += i128::from(digit - b'0') * scale;
            scale /= 10;
        }
        Self(if negative { -nano } else { nano })
    }

    /// Whether the voltage is above zero.
    pub fn is_positive(self) -> bool {
        self.0 > 0
    }
}

impl fmt::Display for Voltage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sign = if self.0 < 0 { "-" } else { "" };
        let abs = self.0.unsigned_abs();
        let int = abs / 1_000_000_000;
        let frac = abs % 1_000_000_000;
        if frac == 0 {
            write!(f, "{sign}{int} V")
        } else {
            let frac = format!("{frac:09}");
            write!(f, "{sign}{int}.{} V", frac.trim_end_matches('0'))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Voltage {
        Voltage::of(&Decimal::try_from(s.to_owned()).unwrap())
    }

    #[test]
    fn voltages_compare_exactly_and_print_as_volts() {
        assert!(v("3.3") < v("3.31"));
        assert!(v("5") > v("3.6"));
        assert_eq!(v("0.000000001").to_string(), "0.000000001 V");
        assert_eq!(v("3.3").to_string(), "3.3 V");
        assert_eq!(v("5").to_string(), "5 V");
        assert_eq!(v("-1.5").to_string(), "-1.5 V");
        assert!(!v("0").is_positive());
        assert!(v("999999999999.999999999") > v("1"));
    }
}
