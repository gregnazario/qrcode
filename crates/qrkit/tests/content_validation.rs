//! Validation and escaping rules of the typed content payloads.

use qrkit::content::{validate_utc_timestamp, CalendarEvent, Content, VCard};

fn payload(c: &Content) -> Result<String, qrkit::Error> {
    c.payload()
}

fn ok(c: &Content) -> String {
    payload(c).expect("payload should validate")
}

fn vcard(name: &str, address: Option<&str>) -> Content {
    Content::VCard(VCard {
        name: name.into(),
        address: address.map(str::to_owned),
        ..Default::default()
    })
}

fn calendar(start: &str, end: &str) -> Content {
    Content::Calendar(CalendarEvent {
        title: "Meeting".into(),
        start_utc: start.into(),
        end_utc: end.into(),
        location: None,
        description: None,
    })
}

/// The payload line starting with `key` (e.g. `"N:"`).
fn line<'a>(payload: &'a str, key: &str) -> &'a str {
    payload
        .lines()
        .find(|l| l.starts_with(key))
        .unwrap_or_else(|| panic!("no {key} line in:\n{payload}"))
}

#[test]
fn vcard_name_components_are_escaped() {
    // N and FN carry the same name, each escaped for its own kind of value.
    let p = ok(&vcard("Doe, Jane", None));
    assert_eq!(line(&p, "N:"), "N:Doe;Jane;;;");
    assert_eq!(line(&p, "FN:"), "FN:Doe\\, Jane");

    let p = ok(&vcard("a;b c", None));
    assert_eq!(line(&p, "N:"), "N:c;a\\;b;;;");

    let p = ok(&vcard("a\\b c", None));
    assert_eq!(line(&p, "N:"), "N:c;a\\\\b;;;");

    // A newline inside the name must not be able to start a new property.
    let p = ok(&vcard("Ada\nTEL:+15550000000 Lovelace", None));
    assert_eq!(line(&p, "N:"), "N:Lovelace;Ada TEL:+15550000000;;;");
    assert_eq!(line(&p, "FN:"), "FN:Ada\\nTEL:+15550000000 Lovelace");
    assert!(
        !p.lines().any(|l| l.starts_with("TEL:")),
        "injected a property:\n{p}"
    );
}

#[test]
fn vcard_given_names_stay_in_the_given_component() {
    // Rule: without a comma, the last token is the family name and
    // everything before it is given names. They belong together in the
    // Given component rather than being spread into the Middle and Prefix
    // components.
    let p = ok(&vcard("Jean Claude Van Damme", None));
    assert_eq!(line(&p, "N:"), "N:Damme;Jean Claude Van;;;");

    // A comma says which part is which, so a family name of several words
    // can be given whole.
    let p = ok(&vcard("Van Damme, Jean Claude", None));
    assert_eq!(line(&p, "N:"), "N:Van Damme;Jean Claude;;;");
}

#[test]
fn vcard_address_keeps_its_separators_and_escapes_its_parts() {
    // ADR is structured: ';' separates the components the caller joined,
    // and anything else that is special in vCard is escaped within them.
    let p = ok(&vcard("Ada", Some("1, High St;Town\\ville")));
    assert_eq!(line(&p, "ADR:"), "ADR:;;1\\, High St;Town\\\\ville");

    // A newline must not be able to start a new property from the address.
    let p = ok(&vcard("Ada", Some("1 High St\nTEL:+15550000000")));
    assert_eq!(line(&p, "ADR:"), "ADR:;;1 High St\\nTEL:+15550000000");
    assert!(
        !p.lines().any(|l| l.starts_with("TEL:")),
        "injected a property:\n{p}"
    );
}

#[test]
fn timestamps_must_be_real_dates_and_times() {
    // Shape alone is not enough: a well-formed but impossible timestamp
    // produces an event that calendar apps reject or misplace.
    for good in [
        "20261201T180000Z",
        "20240229T235959Z",
        "20000229T120000Z",
        "19700101T000000Z",
    ] {
        assert!(
            validate_utc_timestamp(good).is_ok(),
            "{good} should be accepted"
        );
    }
    for bad in [
        "20230229T120000Z", // not a leap year
        "21000229T120000Z", // 2100 is not a leap year
        "20260001T120000Z", // month 0
        "20261301T120000Z", // month 13
        "20261200T120000Z", // day 0
        "20261232T120000Z", // day 32
        "20260431T120000Z", // April has 30 days
        "20261201T240000Z", // hour 24
        "20261201T126000Z", // minute 60
        "20261201T120060Z", // second 60, but not at the end of the day
        "20261201T120061Z", // second 61
    ] {
        assert!(
            validate_utc_timestamp(bad).is_err(),
            "{bad} should be rejected"
        );
    }
    // Second 60 is the one value past 59 that exists: a leap second, at the
    // end of a day that had one.
    assert!(validate_utc_timestamp("20150630T235960Z").is_ok());
    assert!(validate_utc_timestamp("20261231T235960Z").is_ok());
    assert!(payload(&calendar("20261200T120000Z", "20261201T120000Z")).is_err());
}

#[test]
fn url_schemes_are_case_insensitive() {
    for url in [
        "HTTPS://example.com",
        "Http://example.com",
        "https://example.com",
    ] {
        assert_eq!(ok(&Content::Url(url.into())), url);
    }
    assert!(payload(&Content::Url("FTP://example.com".into())).is_err());
}

#[test]
fn geo_rejects_non_finite_coordinates_with_a_clear_message() {
    for c in [
        Content::Geo {
            lat: f64::NAN,
            lon: 0.0,
        },
        Content::Geo {
            lat: 0.0,
            lon: f64::INFINITY,
        },
    ] {
        let err = payload(&c).expect_err("non-finite coordinates must be rejected");
        assert!(err.to_string().contains("finite"), "{err}");
    }
    let err = payload(&Content::Geo {
        lat: 91.0,
        lon: 0.0,
    })
    .unwrap_err();
    assert!(err.to_string().contains("[-90,90]"), "{err}");
}

#[test]
fn email_addresses_are_encoded_into_the_link_rather_than_refused() {
    let email = |to: &str| Content::Email {
        to: to.into(),
        subject: None,
        body: None,
    };
    // Legal in an address, and each would change how a `mailto:` link
    // parses if it were copied in as typed.
    for (given, link) in [
        ("user?query@example.com", "mailto:user%3Fquery@example.com"),
        (
            "sales&support@example.com",
            "mailto:sales%26support@example.com",
        ),
        ("info#1@example.com", "mailto:info%231@example.com"),
    ] {
        assert_eq!(payload(&email(given)).unwrap(), link);
    }
    // The ordinary forms stay as readable as they were.
    for (given, link) in [
        ("ada@example.com", "mailto:ada@example.com"),
        ("ada+tag@example.co.uk", "mailto:ada+tag@example.co.uk"),
        (
            "ada@example.com, grace@example.org",
            "mailto:ada@example.com,grace@example.org",
        ),
        ("ada@example.com,", "mailto:ada@example.com"),
    ] {
        assert_eq!(payload(&email(given)).unwrap(), link, "{given:?}");
    }

    // Not addresses.
    for to in ["a@b", "a@", "@b.com", "a@b.com,c", ""] {
        assert!(payload(&email(to)).is_err(), "{to:?} should be rejected");
    }
    // Whitespace and control characters have no place in one: a display
    // name is not supported, and neither is a second header.
    for to in [
        "a b@example.com",
        "Jane Doe <jane@example.com>",
        "ada@example.com, grace@ example.org",
        "a@example.com\nBcc: x@y.z",
    ] {
        let err = payload(&email(to)).expect_err(&format!("{to:?} should be rejected"));
        assert!(
            err.to_string().contains("must not contain"),
            "{to:?}: {err}"
        );
        // Shown to the user as it is: no doubled spaces left by a broken
        // line continuation.
        assert!(!err.to_string().contains("  "), "{to:?}: {err}");
    }
}
