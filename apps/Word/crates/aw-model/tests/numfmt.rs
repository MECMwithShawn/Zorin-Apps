//! Number formats shared by list labels and PAGE fields.

use aw_model::{NumFmt, format_number, format_page_number, number_to_words};

/// Independent roman encoder (digit tables) to check every value 1..=3999.
fn roman_reference(n: u32) -> String {
    const TH: [&str; 4] = ["", "M", "MM", "MMM"];
    const H: [&str; 10] = ["", "C", "CC", "CCC", "CD", "D", "DC", "DCC", "DCCC", "CM"];
    const T: [&str; 10] = ["", "X", "XX", "XXX", "XL", "L", "LX", "LXX", "LXXX", "XC"];
    const O: [&str; 10] = ["", "I", "II", "III", "IV", "V", "VI", "VII", "VIII", "IX"];
    format!(
        "{}{}{}{}",
        TH[(n / 1000) as usize],
        H[(n / 100 % 10) as usize],
        T[(n / 10 % 10) as usize],
        O[(n % 10) as usize]
    )
}

/// Independent roman parser: the value a numeral denotes.
fn roman_value(s: &str) -> u32 {
    let v = |c| match c {
        'I' => 1,
        'V' => 5,
        'X' => 10,
        'L' => 50,
        'C' => 100,
        'D' => 500,
        'M' => 1000,
        _ => panic!("not roman: {c}"),
    };
    let digits: Vec<u32> = s.chars().map(v).collect();
    let mut total = 0;
    for (i, d) in digits.iter().enumerate() {
        if digits.get(i + 1).is_some_and(|next| next > d) {
            total -= *d as i64;
        } else {
            total += *d as i64;
        }
    }
    total as u32
}

#[test]
fn roman_1_to_3999() {
    for n in 1..=3999 {
        let upper = format_number(n, &NumFmt::UpperRoman);
        assert_eq!(upper, roman_reference(n), "{n}");
        assert_eq!(roman_value(&upper), n);
        assert_eq!(
            format_number(n, &NumFmt::LowerRoman),
            upper.to_ascii_lowercase()
        );
    }
}

#[test]
fn roman_spot_values() {
    let cases = [
        (1, "I"),
        (2, "II"),
        (3, "III"),
        (4, "IV"),
        (5, "V"),
        (9, "IX"),
        (14, "XIV"),
        (19, "XIX"),
        (40, "XL"),
        (44, "XLIV"),
        (90, "XC"),
        (99, "XCIX"),
        (400, "CD"),
        (444, "CDXLIV"),
        (900, "CM"),
        (1999, "MCMXCIX"),
        (2026, "MMXXVI"),
        (3888, "MMMDCCCLXXXVIII"),
        (3999, "MMMCMXCIX"),
    ];
    for (n, s) in cases {
        assert_eq!(format_number(n, &NumFmt::UpperRoman), s);
    }
    assert_eq!(format_number(0, &NumFmt::UpperRoman), "0");
    assert_eq!(format_number(5000, &NumFmt::UpperRoman), "MMMMM");
    assert_eq!(format_number(32_768, &NumFmt::UpperRoman), "32768");
}

#[test]
fn letters_1_to_60() {
    let expected = "a b c d e f g h i j k l m n o p q r s t u v w x y z \
        aa bb cc dd ee ff gg hh ii jj kk ll mm nn oo pp qq rr ss tt uu vv ww xx yy zz \
        aaa bbb ccc ddd eee fff ggg hhh";
    let expected: Vec<&str> = expected.split_whitespace().collect();
    assert_eq!(expected.len(), 60);
    for (i, want) in expected.iter().enumerate() {
        let n = i as u32 + 1;
        assert_eq!(format_number(n, &NumFmt::LowerLetter), *want, "{n}");
        assert_eq!(
            format_number(n, &NumFmt::UpperLetter),
            want.to_ascii_uppercase(),
            "{n}"
        );
    }
    assert_eq!(format_number(78, &NumFmt::LowerLetter), "zzz");
    assert_eq!(format_number(0, &NumFmt::LowerLetter), "0");
}

#[test]
fn decimal_and_decimal_zero() {
    for n in 1..=9 {
        assert_eq!(format_number(n, &NumFmt::DecimalZero), format!("0{n}"));
        assert_eq!(format_number(n, &NumFmt::Decimal), n.to_string());
    }
    assert_eq!(format_number(10, &NumFmt::DecimalZero), "10");
    assert_eq!(format_number(100, &NumFmt::DecimalZero), "100");
    assert_eq!(format_number(0, &NumFmt::DecimalZero), "00");
    assert_eq!(format_number(u32::MAX, &NumFmt::Decimal), "4294967295");
}

#[test]
fn ordinals() {
    let cases = [
        (0, "0th"),
        (1, "1st"),
        (2, "2nd"),
        (3, "3rd"),
        (4, "4th"),
        (10, "10th"),
        (11, "11th"),
        (12, "12th"),
        (13, "13th"),
        (21, "21st"),
        (22, "22nd"),
        (23, "23rd"),
        (101, "101st"),
        (111, "111th"),
        (112, "112th"),
        (113, "113th"),
        (1000, "1000th"),
    ];
    for (n, s) in cases {
        assert_eq!(format_number(n, &NumFmt::Ordinal), s);
    }
}

#[test]
fn cardinal_and_ordinal_text() {
    let cardinal = [
        (1, "One"),
        (7, "Seven"),
        (13, "Thirteen"),
        (20, "Twenty"),
        (21, "Twenty-one"),
        (99, "Ninety-nine"),
        (100, "One hundred"),
        (105, "One hundred five"),
        (1000, "One thousand"),
        (1234, "One thousand two hundred thirty-four"),
        (1_000_000, "One million"),
    ];
    for (n, s) in cardinal {
        assert_eq!(format_number(n, &NumFmt::CardinalText), s);
    }
    let ordinal = [
        (1, "First"),
        (2, "Second"),
        (3, "Third"),
        (4, "Fourth"),
        (5, "Fifth"),
        (8, "Eighth"),
        (9, "Ninth"),
        (11, "Eleventh"),
        (12, "Twelfth"),
        (20, "Twentieth"),
        (21, "Twenty-first"),
        (40, "Fortieth"),
        (100, "One hundredth"),
        (101, "One hundred first"),
        (1_000_000, "One millionth"),
    ];
    for (n, s) in ordinal {
        assert_eq!(format_number(n, &NumFmt::OrdinalText), s);
    }
    assert_eq!(number_to_words(42, false), "forty-two");
    assert_eq!(number_to_words(42, true), "forty-second");
    assert_eq!(number_to_words(0, true), "zeroth");
    assert_eq!(
        number_to_words(u32::MAX, false),
        "four billion two hundred ninety-four million nine hundred sixty-seven thousand two hundred ninety-five"
    );
}

#[test]
fn bullet_and_none_are_empty() {
    assert_eq!(format_number(3, &NumFmt::Bullet), "");
    assert_eq!(format_number(3, &NumFmt::None), "");
}

#[test]
fn page_number_formats() {
    assert_eq!(format_page_number(7, None), "7");
    assert_eq!(format_page_number(7, Some("decimal")), "7");
    assert_eq!(format_page_number(7, Some("lowerRoman")), "vii");
    assert_eq!(format_page_number(7, Some("upperRoman")), "VII");
    assert_eq!(format_page_number(7, Some("lowerLetter")), "g");
    assert_eq!(format_page_number(7, Some("upperLetter")), "G");
    assert_eq!(format_page_number(7, Some("numberInDash")), "- 7 -");
    assert_eq!(format_page_number(7, Some("decimalZero")), "07");
    assert_eq!(format_page_number(7, Some("ordinal")), "7th");
    assert_eq!(format_page_number(7, Some("none")), "");
    assert_eq!(
        format_page_number(7, Some("hebrew1")),
        "7",
        "unsupported formats fall back to decimal"
    );
    assert_eq!(format_page_number(7, Some("")), "7");
}
