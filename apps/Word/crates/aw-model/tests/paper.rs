//! Paper size from the locale (explicit values; the process environment is never changed).

use aw_model::SectionProps;
use aw_model::template::{Paper, language_tag_from_locale};

#[test]
fn locale_names() {
    let letter = [
        "en_US.UTF-8",
        "en_US",
        "en_CA.UTF-8",
        "fr_CA.UTF-8",
        "es_MX.UTF-8",
        "en_PH.UTF-8",
        "fil_PH",
        "es_CL.UTF-8",
        "es_CO.UTF-8",
        "es_VE.UTF-8",
        "es_PR.UTF-8",
        "es_US.UTF-8",
        "en_us.utf8",
        "en-US",
        "C",
        "C.UTF-8",
        "POSIX",
        "",
    ];
    for name in letter {
        assert_eq!(Paper::from_locale_name(name), Paper::Letter, "{name}");
    }
    let a4 = [
        "en_GB.UTF-8",
        "de_DE@euro",
        "de_DE.UTF-8",
        "fr_FR",
        "en_AU.UTF-8",
        "en_IN",
        "ja_JP.UTF-8",
        "pt_BR.UTF-8",
        "es_ES",
        "de",
        "sr_RS@latin",
    ];
    for name in a4 {
        assert_eq!(Paper::from_locale_name(name), Paper::A4, "{name}");
    }
}

#[test]
fn precedence_lc_all_lc_paper_lc_measurement_lang() {
    use Paper::*;
    let f = Paper::from_locale_values;
    assert_eq!(f(None, None, None, None), Letter, "unset");
    assert_eq!(f(None, None, None, Some("en_GB.UTF-8")), A4);
    assert_eq!(f(None, None, None, Some("en_CA.UTF-8")), Letter);
    assert_eq!(
        f(None, None, Some("de_DE.UTF-8"), Some("en_US.UTF-8")),
        A4,
        "LC_MEASUREMENT beats LANG"
    );
    assert_eq!(
        f(
            None,
            Some("en_US.UTF-8"),
            Some("de_DE.UTF-8"),
            Some("en_GB.UTF-8")
        ),
        Letter,
        "LC_PAPER beats both"
    );
    assert_eq!(
        f(Some("en_GB.UTF-8"), Some("en_US.UTF-8"), None, None),
        A4,
        "LC_ALL beats everything"
    );
    assert_eq!(
        f(Some(""), Some("en_US.UTF-8"), None, Some("en_GB.UTF-8")),
        Letter,
        "empty values are unset"
    );
    assert_eq!(f(Some("   "), None, None, Some("en_GB.UTF-8")), A4);
    assert_eq!(
        f(Some("C"), None, None, Some("en_GB.UTF-8")),
        Letter,
        "C locale"
    );
}

#[test]
fn from_locale_reads_the_environment_without_panicking() {
    let p = Paper::from_locale();
    assert!(matches!(p, Paper::Letter | Paper::A4));
}

#[test]
fn sections() {
    assert_eq!(Paper::Letter.section(), SectionProps::letter());
    let a4 = Paper::A4.section();
    assert_eq!(a4, SectionProps::a4());
    assert_eq!(
        (
            a4.page_width,
            a4.page_height,
            a4.margin_header,
            a4.columns.space
        ),
        (11906, 16838, 708, 708)
    );
    assert_eq!(a4.text_width(), 9026);
}

#[test]
fn language_tags() {
    assert_eq!(
        language_tag_from_locale("en_GB.UTF-8").as_deref(),
        Some("en-GB")
    );
    assert_eq!(
        language_tag_from_locale("de_DE@euro").as_deref(),
        Some("de-DE")
    );
    assert_eq!(language_tag_from_locale("fr").as_deref(), Some("fr"));
    assert_eq!(language_tag_from_locale("C.UTF-8"), None);
    assert_eq!(language_tag_from_locale("POSIX"), None);
    assert_eq!(language_tag_from_locale(""), None);
    assert_eq!(language_tag_from_locale("x\"y_Z"), None);
}
