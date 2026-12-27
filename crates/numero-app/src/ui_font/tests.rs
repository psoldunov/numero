use super::*;

/// A desktop font of `family` at `size_px`, wrapped as the parsers return
/// it.
fn font(family: &str, size_px: Option<f32>) -> Option<DesktopFont> {
    Some(DesktopFont {
        family: family.to_owned(),
        size_px,
    })
}

#[test]
fn a_pango_description_gives_its_family_and_size() {
    assert_eq!(
        parse_pango("Cantarell 12", &[]),
        font("Cantarell", Some(16.))
    );
    assert_eq!(
        parse_pango("SF Pro Display  10", &[]),
        font("SF Pro Display", Some(10. * PX_PER_PT))
    );
    assert_eq!(
        parse_pango("Noto Sans Bold Italic 9", &[]),
        font("Noto Sans", Some(12.))
    );
    assert_eq!(
        parse_pango("Inter, Noto Sans 14px", &[]),
        font("Inter", Some(14.))
    );
    assert_eq!(parse_pango("Adwaita Sans", &[]), font("Adwaita Sans", None));
    assert_eq!(
        parse_pango("JetBrainsMonoNL Nerd Font  10", &[]),
        font("JetBrainsMonoNL Nerd Font", Some(10. * PX_PER_PT))
    );
    assert_eq!(parse_pango("  12 ", &[]), None);
    assert_eq!(parse_pango("", &[]), None);
}

#[test]
fn variations_and_features_after_the_size_are_left_out() {
    let expected = font("Adwaita Sans", Some(11. * PX_PER_PT));
    assert_eq!(parse_pango("Adwaita Sans 11 @wght=400", &[]), expected);
    assert_eq!(parse_pango("Adwaita Sans 11 #liga=0", &[]), expected);
    assert_eq!(
        parse_pango("Adwaita Sans 11 @wght=400 #liga=0", &[]),
        expected
    );
}

#[test]
fn every_pango_style_word_is_left_out_of_the_family() {
    let words = "Normal Roman Oblique Italic Small-Caps All-Small-Caps Petite-Caps \
                 All-Petite-Caps Unicase Title-Caps Thin Ultra-Light Extra-Light Light \
                 Semi-Light Demi-Light Book Regular Medium Semi-Bold Demi-Bold Bold \
                 Ultra-Bold Extra-Bold Heavy Black Ultra-Heavy Extra-Heavy Ultra-Black \
                 Extra-Black Ultra-Condensed Extra-Condensed Condensed Semi-Condensed \
                 Semi-Expanded Expanded Extra-Expanded Ultra-Expanded SemiBold semicondensed";
    for word in words.split_whitespace() {
        assert_eq!(
            parse_pango(&format!("Noto Sans {word} 10"), &[]),
            font("Noto Sans", Some(10. * PX_PER_PT)),
            "{word}"
        );
    }
}

#[test]
fn an_installed_family_keeps_the_style_word_its_name_ends_in() {
    let names = vec![
        "Noto Sans SemiCondensed".to_owned(),
        "Arial Black".to_owned(),
    ];
    assert_eq!(
        parse_pango("noto sans semicondensed 10", &names),
        font("noto sans semicondensed", Some(10. * PX_PER_PT))
    );
    assert_eq!(
        parse_pango("Arial Black Italic 12", &names),
        font("Arial Black", Some(16.))
    );
}

#[test]
fn a_qt_font_string_gives_its_family_and_size() {
    assert_eq!(
        parse_qt("SF Pro Display,10,-1,5,400,0,0,0,0,0,0,0,0,0,0,1"),
        font("SF Pro Display", Some(10. * PX_PER_PT))
    );
    assert_eq!(
        parse_qt("Noto Sans,-1,15,5,400"),
        font("Noto Sans", Some(15.))
    );
    assert_eq!(parse_qt("Noto Sans"), font("Noto Sans", None));
    assert_eq!(parse_qt(",10"), None);
}

#[test]
fn kdeglobals_gives_the_general_group_font_for_each_role() {
    let file = "[WM]\nfont=Wrong,9\n\n[General]\nColorScheme=Breeze\n\
                fixed=Hack,10,-1,5,400,0,0,0,0,0,0,0,0,0,0,1,,0,0\n\
                font=Noto Sans,9,-1,5,400,0,0,0,0,0,0,0,0,0,0,1\nmenuFont=Other,10\n";
    assert_eq!(
        kde_general_font(file, Role::Ui.kde_key()),
        font("Noto Sans", Some(12.))
    );
    assert_eq!(
        kde_general_font(file, Role::Mono.kde_key()),
        font("Hack", Some(10. * PX_PER_PT))
    );
    assert_eq!(
        kde_general_font("[General]\nColorScheme=Breeze\n", "font"),
        None
    );
}

#[test]
fn each_role_reads_its_own_settings() {
    assert_eq!(
        (
            Role::Mono.kde_key(),
            Role::Mono.portal_key(),
            Role::Mono.generic_family()
        ),
        ("fixed", "monospace-font-name", "monospace")
    );
    assert_eq!(
        (
            Role::Ui.kde_key(),
            Role::Ui.portal_key(),
            Role::Ui.generic_family()
        ),
        ("font", "font-name", "sans-serif")
    );
}

#[test]
fn labels_come_out_at_the_desktop_size() {
    let ten_points = DesktopFont {
        family: "SF Pro Display".to_owned(),
        size_px: Some(10. * PX_PER_PT),
    };
    let rem = ten_points.rem_px().unwrap();
    assert!((rem * LABEL_REMS - 10. * PX_PER_PT).abs() < 0.001);
    let no_size = DesktopFont {
        size_px: None,
        ..ten_points.clone()
    };
    assert_eq!(no_size.rem_px(), None, "no size: the theme keeps its own");
    let huge = DesktopFont {
        size_px: Some(400.),
        ..ten_points
    };
    assert_eq!(
        huge.rem_px(),
        Some(TEXT_PX.1 / LABEL_REMS),
        "a broken size is clamped"
    );
}

#[test]
fn a_kde_family_that_isnt_installed_gives_way_to_fontconfigs() {
    let names = vec!["Noto Sans".to_owned()];
    let generic = || Some("Noto Sans".to_owned());
    assert_eq!(
        starting_font(font("Gone Sans", Some(12.)), &names, generic),
        font("Noto Sans", Some(12.))
    );
    assert_eq!(
        starting_font(font("noto sans", Some(12.)), &names, || None),
        font("noto sans", Some(12.))
    );
    assert_eq!(
        starting_font(None, &names, generic),
        font("Noto Sans", None)
    );
    assert_eq!(
        starting_font(font("Gone Sans", Some(12.)), &names, || None),
        font("Gone Sans", Some(12.))
    );
}

#[test]
fn an_installed_family_matches_without_case() {
    let names = vec!["SF Pro Display".to_owned(), "Noto Sans".to_owned()];
    assert_eq!(installed("sf pro display", &names), Some("SF Pro Display"));
    assert_eq!(installed("Cantarell", &names), None);
}
