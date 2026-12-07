use super::*;

#[test]
fn parses_bounded_valve_keyvalues_transform() {
    let transform = parse_overview_text(
        br#"
            // standard overview metadata
            "de_safe"
            {
                "pos_x" "-2476"
                "pos_y" "3239.5"
                "scale" "4.4"
                "rotate" "1"
                "zoom" "1.25"
                "unknown" { "nested" "accepted" }
            }
        "#,
    )
    .expect("parse overview");
    assert_eq!(
        transform,
        RadarTransform {
            pos_x: -2476.0,
            pos_y: 3239.5,
            scale: 4.4,
            rotate: Some(true),
            zoom: Some(1.25),
        }
    );
}

#[test]
fn treats_valve_zero_zoom_as_unspecified_without_relaxing_scale() {
    let transform = parse_overview_text(
        br#""de_mirage" { "pos_x" "-3230" "pos_y" "1713" "scale" "5" "zoom" "0" }"#,
    )
    .expect("Valve uses zoom=0 for Mirage");

    assert_eq!(transform.zoom, None);
    assert!(
        parse_overview_text(
            br#""invalid" { "pos_x" "0" "pos_y" "0" "scale" "0" "zoom" "0" }"#,
        )
        .is_err()
    );
}

#[test]
fn rejects_malformed_non_finite_duplicate_and_control_data() {
    for input in [
        br#""map" { "pos_x" "0" "pos_y" "0" }"#.as_slice(),
        br#""map" { "pos_x" "0" "pos_y" "0" "scale" "0" }"#.as_slice(),
        br#""map" { "pos_x" "NaN" "pos_y" "0" "scale" "1" }"#.as_slice(),
        br#""map" { "pos_x" "0" "pos_y" "0" "scale" "1" "scale" "2" }"#.as_slice(),
        b"\"map\" { \"pos_x\" \"0\" \"pos_y\" \"0\" \"scale\" \"1\" \"x\" \"bad\x01\" }",
        br#""map" { "pos_x" "0" "pos_y" "0" "scale" "1" "#,
    ] {
        assert!(parse_overview_text(input).is_err(), "accepted {input:?}");
    }
}

#[test]
fn enforces_text_token_and_depth_limits() {
    let input = br#""map" { "pos_x" "0" "pos_y" "0" "scale" "1" }"#;
    assert!(matches!(
        parse_overview_text_with_limits(
            input,
            OverviewTextLimits {
                max_bytes: input.len() - 1,
                ..OverviewTextLimits::default()
            }
        ),
        Err(SourceAssetError::LimitExceeded {
            kind: "radar overview text",
            ..
        })
    ));
    assert!(matches!(
        parse_overview_text_with_limits(
            input,
            OverviewTextLimits {
                max_token_length: 2,
                ..OverviewTextLimits::default()
            }
        ),
        Err(SourceAssetError::LimitExceeded {
            kind: "radar overview token",
            ..
        })
    ));
    assert!(
        parse_overview_text_with_limits(
            br#""map" { "nested" { "pos_x" "0" "pos_y" "0" "scale" "1" } }"#,
            OverviewTextLimits {
                max_depth: 1,
                ..OverviewTextLimits::default()
            }
        )
        .is_err()
    );
}
