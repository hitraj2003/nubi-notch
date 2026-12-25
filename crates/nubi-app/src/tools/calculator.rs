//! Small, bounded expression parser; no evaluation engine or script execution.
/// The line after one of the sign keys.
pub fn key(line: &str, key: &str) -> String {
    if key == "C" { String::new() } else { format!("{line}{key}") }
}
/// Typed digits go on from an answer as a new sum; a sign goes on with the answer itself.
pub fn after_answer(line: &str, answer: &str) -> Option<String> {
    let more = line.strip_prefix(answer)?;
    more.starts_with(|c: char| c.is_ascii_digit() || c == '.' || c == '(').then(|| more.into())
}
/// What belongs to a plain number: a sign in front, digits and one point.
pub fn number_text(text: &str) -> String {
    let text = text.trim();
    let mut number = String::from(if text.starts_with(['-', '−']) { "-" } else { "" });
    let (mut digits, mut point) = (0, false);
    for c in text.chars() {
        match c {
            // 15 digits are as many as the result can hold exactly.
            '0'..='9' if digits < 15 => {
                if matches!(number.as_str(), "0" | "-0") {
                    number.pop();
                }
                number.push(c);
                digits += 1;
            }
            '.' if !point => {
                if digits == 0 {
                    number.push('0');
                }
                number.push('.');
                point = true;
            }
            _ => {}
        }
    }
    number
}
pub fn calculate(input: &str) -> Result<String, String> {
    // The keys show the signs people know; the parser takes the ASCII ones.
    let input = &input.replace('×', "*").replace('÷', "/").replace('−', "-");
    let input = input.trim();
    if input.is_empty() {
        return Ok(String::new());
    }
    if input.len() > 1024 {
        return Err("Expression too long".into());
    }
    let (value, suffix) = if let Some((left, target)) = input.rsplit_once(" to ") {
        let (expression, source) = left
            .trim()
            .rsplit_once(char::is_whitespace)
            .ok_or("Use: 12 cm to in")?;
        (
            convert(evaluate(expression)?, source, target.trim())?,
            target.trim(),
        )
    } else {
        (evaluate(input)?, "")
    };
    let number = if value != 0. && (value.abs() < 0.000001 || value.abs() >= 1e12) {
        format!("{value:.8e}")
    } else {
        let text = format!("{value:.10}");
        let text = text.trim_end_matches('0').trim_end_matches('.');
        if text == "-0" {
            "0".into()
        } else {
            text.into()
        }
    };
    Ok(if suffix.is_empty() {
        number
    } else {
        format!("{number} {suffix}")
    })
}

pub fn evaluate(expression: &str) -> Result<f64, String> {
    let mut parser = Parser {
        text: expression.as_bytes(),
        at: 0,
        depth: 0,
    };
    if expression.len() > 1024 {
        return Err("Expression too long".into());
    }
    let value = parser.sum()?;
    parser.space();
    if parser.at != parser.text.len() {
        return Err("Unexpected input".into());
    }
    finite(value)
}
fn finite(value: f64) -> Result<f64, String> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err("Result is not finite".into())
    }
}
struct Parser<'a> {
    text: &'a [u8],
    at: usize,
    depth: usize,
}
impl Parser<'_> {
    fn space(&mut self) {
        while self.text.get(self.at).is_some_and(u8::is_ascii_whitespace) {
            self.at += 1;
        }
    }
    fn take(&mut self, token: u8) -> bool {
        self.space();
        if self.text.get(self.at) == Some(&token) {
            self.at += 1;
            true
        } else {
            false
        }
    }
    fn sum(&mut self) -> Result<f64, String> {
        let mut value = self.product()?;
        loop {
            if self.take(b'+') {
                value = finite(value + self.product()?)?;
            } else if self.take(b'-') {
                value = finite(value - self.product()?)?;
            } else {
                return Ok(value);
            }
        }
    }
    fn product(&mut self) -> Result<f64, String> {
        let mut value = self.unary()?;
        loop {
            if self.take(b'*') {
                value = finite(value * self.unary()?)?;
            } else if self.take(b'/') {
                let divisor = self.unary()?;
                if divisor == 0. {
                    return Err("Division by zero".into());
                }
                value = finite(value / divisor)?;
            } else if self.take(b'%') {
                let divisor = self.unary()?;
                if divisor == 0. {
                    return Err("Remainder by zero".into());
                }
                value %= divisor;
            } else {
                return Ok(value);
            }
        }
    }
    fn unary(&mut self) -> Result<f64, String> {
        self.depth += 1;
        if self.depth > 64 {
            return Err("Expression nested too deeply".into());
        }
        let result = if self.take(b'+') {
            self.unary()
        } else if self.take(b'-') {
            self.unary().map(|v| -v)
        } else {
            self.power()
        };
        self.depth -= 1;
        result
    }
    fn power(&mut self) -> Result<f64, String> {
        let value = self.primary()?;
        if self.take(b'^') {
            finite(value.powf(self.unary()?))
        } else {
            Ok(value)
        }
    }
    fn primary(&mut self) -> Result<f64, String> {
        if self.take(b'(') {
            let value = self.sum()?;
            if !self.take(b')') {
                return Err("Missing closing parenthesis".into());
            }
            return Ok(value);
        }
        self.space();
        let start = self.at;
        while self
            .text
            .get(self.at)
            .is_some_and(|b| b.is_ascii_digit() || *b == b'.')
        {
            self.at += 1;
        }
        if matches!(self.text.get(self.at), Some(b'e' | b'E')) {
            self.at += 1;
            if matches!(self.text.get(self.at), Some(b'+' | b'-')) {
                self.at += 1;
            }
            while self.text.get(self.at).is_some_and(u8::is_ascii_digit) {
                self.at += 1;
            }
        }
        let text = std::str::from_utf8(&self.text[start..self.at]).map_err(|_| "Invalid number")?;
        finite(text.parse().map_err(|_| "Enter a number or expression")?)
    }
}

// Each unit maps to an SI base using base = value * scale + offset.
fn unit(name: &str) -> Option<(u8, f64, f64)> {
    let (family, scale, offset) = match name.to_ascii_lowercase().as_str() {
        "m" => (0, 1., 0.),
        "km" => (0, 1000., 0.),
        "cm" => (0, 0.01, 0.),
        "mm" => (0, 0.001, 0.),
        "in" => (0, 0.0254, 0.),
        "ft" => (0, 0.3048, 0.),
        "yd" => (0, 0.9144, 0.),
        "mi" => (0, 1609.344, 0.),
        "kg" => (1, 1., 0.),
        "g" => (1, 0.001, 0.),
        "mg" => (1, 0.000001, 0.),
        "lb" => (1, 0.45359237, 0.),
        "oz" => (1, 0.028349523125, 0.),
        "c" | "°c" => (2, 1., 273.15),
        "f" | "°f" => (2, 5. / 9., 273.15 - 32. * 5. / 9.),
        "k" => (2, 1., 0.),
        "b" => (3, 1., 0.),
        "kb" => (3, 1e3, 0.),
        "mb" => (3, 1e6, 0.),
        "gb" => (3, 1e9, 0.),
        "tb" => (3, 1e12, 0.),
        "kib" => (3, 1024., 0.),
        "mib" => (3, 1048576., 0.),
        "gib" => (3, 1073741824., 0.),
        "tib" => (3, 1099511627776., 0.),
        "ms" => (4, 0.001, 0.),
        "s" | "sec" => (4, 1., 0.),
        "min" => (4, 60., 0.),
        "h" | "hr" => (4, 3600., 0.),
        "d" => (4, 86400., 0.),
        "wk" => (4, 604800., 0.),
        _ => return None,
    };
    Some((family, scale, offset))
}
pub fn convert(value: f64, source: &str, target: &str) -> Result<f64, String> {
    let (a, scale_a, offset_a) = unit(source).ok_or("Unknown source unit")?;
    let (b, scale_b, offset_b) = unit(target).ok_or("Unknown target unit")?;
    if a != b {
        return Err("Units measure different quantities".into());
    }
    finite((value * scale_a + offset_a - offset_b) / scale_b)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keys_build_lines_and_numbers() {
        assert_eq!(key("7", "×"), "7×");
        assert_eq!(key("7×8", "C"), "");
        assert_eq!(after_answer("569", "56").as_deref(), Some("9"));
        assert_eq!(after_answer("56+", "56"), None);
        assert_eq!(after_answer("5", "56"), None, "part of the answer was deleted");
        assert_eq!(calculate("7×8−6÷2").unwrap(), "53");
        for (text, number) in [("", ""), ("05", "5"), ("0", "0"), (".", "0."), ("1.5.", "1.5"), ("-12", "-12"), ("-", "-"), ("-0", "-0"), ("12 cm", "12"), ("1,234.5", "1234.5"), ("1234567890123456", "123456789012345"), ("0.05", "0.05")] {
            assert_eq!(number_text(text), number, "{text}");
        }
    }
    #[test]
    fn precedence_and_associativity() {
        for (input, expected) in [
            ("2+3*4", 14.),
            ("(2+3)*4", 20.),
            ("2^3^2", 512.),
            ("-2^2", -4.),
            ("2^-3", 0.125),
            ("17%5", 2.),
            ("1e-3 + .5", 0.501),
        ] {
            assert!(
                (evaluate(input).unwrap() - expected).abs() < 1e-10,
                "{input}"
            );
        }
    }
    #[test]
    fn invalid_and_unbounded_inputs() {
        for input in [
            "", "1/0", "1%0", "(2+3", "1abc", "1..2", "2(3)", "(-1)^.5", "1e999",
        ] {
            assert!(evaluate(input).is_err(), "{input}");
        }
        assert!(evaluate(&"-".repeat(1000)).is_err());
        assert!(evaluate(&format!("{}1{}", "(".repeat(70), ")".repeat(70))).is_err());
    }
    #[test]
    fn all_conversion_families() {
        for (value, source, target, expected) in [
            (1., "mi", "km", 1.609344),
            (1., "lb", "g", 453.59237),
            (32., "F", "C", 0.),
            (100., "C", "K", 373.15),
            (1., "GiB", "MiB", 1024.),
            (2., "h", "min", 120.),
        ] {
            assert!((convert(value, source, target).unwrap() - expected).abs() < 1e-8);
        }
        assert!(convert(1., "m", "kg").is_err());
        assert!(convert(1., "m", "bad").is_err());
        assert_eq!(calculate("(2+3) km to m").unwrap(), "5000 m");
        assert_eq!(calculate("32 F to C").unwrap(), "0 C");
        assert_eq!(calculate("1e-15").unwrap(), "1.00000000e-15");
    }
}
