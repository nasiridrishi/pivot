//! Protocol numbers must say where they were verified.

const FILES: &[(&str, &str)] = &[
    ("andeth-rndis", include_str!("../src/consts.rs")),
    ("andeth-usb", include_str!("../../andeth-usb/src/consts.rs")),
    (
        "tether-helper",
        include_str!("../../tether-helper/src/consts.rs"),
    ),
    ("tetherd", include_str!("../../tetherd/src/consts.rs")),
];

#[test]
fn every_constant_has_a_source_comment() {
    for (name, text) in FILES {
        let lines: Vec<&str> = text.lines().collect();
        let mut checked = 0;
        for (i, line) in lines.iter().enumerate() {
            if line.starts_with("pub const") {
                let above = i.checked_sub(1).map_or("", |j| lines[j]);
                assert!(
                    above.starts_with("// Source: "),
                    "{name}: no source for `{line}`"
                );
                checked += 1;
            }
        }
        assert!(checked > 0, "{name}: no constants found");
    }
}
