use mapshoot::{Basemap, Bounds, Options, Style, Viewport, gpx, render};
use serde_json::{Value, json};
use std::process::{Command, Output};
use tiny_skia::Pixmap;

fn convert(text: &str) -> Value {
    gpx::to_geojson(text, &Style::default()).unwrap()
}

fn features(value: &Value) -> &Vec<Value> {
    value["features"].as_array().unwrap()
}

fn role<'a>(value: &'a Value, role: &str) -> Vec<&'a Value> {
    features(value)
        .iter()
        .filter(|feature| feature["properties"]["gpx"] == role)
        .collect()
}

fn rgb(image: &Pixmap, x: u32, y: u32) -> [u8; 3] {
    let p = image.pixel(x, y).unwrap().demultiply();
    [p.red(), p.green(), p.blue()]
}

fn cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_mapshoot"))
        .env("MAPSHOOT_CACHE_DIR", "")
        .args(args)
        .output()
        .unwrap()
}

const SAMPLE: &str = r#"<?xml version="1.0"?>
<gpx version="1.1" xmlns="http://www.topografix.com/GPX/1/1">
  <wpt lat="1" lon="2"><name> Summit </name></wpt>
  <rte>
    <rtept lat="0" lon="0"/><rtept lat="0" lon="1"/><rtept lat="1" lon="1"/><rtept lat="1" lon="0"/>
  </rte>
  <trk>
    <trkseg><trkpt lat="0" lon="0"/><trkpt lat="0" lon="1"/></trkseg>
    <trkseg><trkpt lat="1" lon="1"/><trkpt lat="1" lon="2"/></trkseg>
    <trkseg><trkpt lat="5" lon="5"/></trkseg>
  </trk>
</gpx>"#;

#[test]
fn features_are_emitted_in_drawing_order_with_roles() {
    let value = convert(SAMPLE);
    let roles: Vec<_> = features(&value)
        .iter()
        .map(|feature| feature["properties"]["gpx"].as_str().unwrap())
        .collect();
    assert_eq!(
        roles,
        [
            "casing",
            "casing",
            "track",
            "route",
            "route-point",
            "waypoint",
            "end",
            "start",
            "end",
            "start"
        ]
    );
}

#[test]
fn track_segments_stay_separate_and_single_points_are_not_lines() {
    let value = convert(SAMPLE);
    let track = role(&value, "track")[0];
    assert_eq!(
        track["geometry"],
        json!({"type": "MultiLineString", "coordinates": [[[0.0, 0.0], [1.0, 0.0]], [[1.0, 1.0], [2.0, 1.0]]]})
    );
    // The lone point of the third segment still ends the track.
    let end = role(&value, "end")[0];
    assert_eq!(end["geometry"]["coordinates"], json!([5.0, 5.0]));
    assert_eq!(end["properties"]["marker-symbol"], "B");
    let start = role(&value, "start")[0];
    assert_eq!(start["geometry"]["coordinates"], json!([0.0, 0.0]));
    assert_eq!(start["properties"]["marker-symbol"], "A");
    assert_eq!(start["properties"]["marker-size"], "large");
}

#[test]
fn tracks_take_the_style_color_and_routes_are_dashed() {
    let style = Style {
        color: "#112233".into(),
        weight: 4.0,
        ..Style::default()
    };
    let value = gpx::to_geojson(SAMPLE, &style).unwrap();
    // The track comes after the route in the file but is colored first.
    let track = &role(&value, "track")[0]["properties"];
    assert_eq!(track["stroke"], "#112233");
    assert!(track.get("stroke-dasharray").is_none());
    let route = &role(&value, "route")[0]["properties"];
    assert_eq!(route["stroke"], "#e8590c");
    assert_eq!(route["stroke-dasharray"], json!([12.0, 12.0]));
    for casing in role(&value, "casing") {
        assert_eq!(casing["properties"]["stroke"], "#ffffff");
        assert_eq!(casing["properties"]["stroke-width"], json!(8.0));
    }
    let points = role(&value, "route-point")[0];
    assert_eq!(
        points["geometry"]["coordinates"],
        json!([[1.0, 0.0], [1.0, 1.0]])
    );
    assert_eq!(points["properties"]["marker-color"], "#e8590c");
    let waypoint = role(&value, "waypoint")[0];
    assert_eq!(
        waypoint["properties"],
        json!({"gpx": "waypoint", "name": "Summit"})
    );
}

#[test]
fn zero_weight_draws_no_casing_or_dashes() {
    let style = Style {
        weight: 0.0,
        ..Style::default()
    };
    let value = gpx::to_geojson(SAMPLE, &style).unwrap();
    assert!(role(&value, "casing").is_empty());
    assert!(
        role(&value, "route")[0]["properties"]
            .get("stroke-dasharray")
            .is_none()
    );
}

#[test]
fn garmin_display_color_and_gpx_1_0() {
    let value = convert(
        r#"<gpx version="1.0" xmlns="http://www.topografix.com/GPX/1/0"
               xmlns:gpxx="http://www.garmin.com/xmlschemas/GpxExtensions/v3">
          <trk>
            <extensions><gpxx:TrackExtension><gpxx:DisplayColor>DarkGreen</gpxx:DisplayColor></gpxx:TrackExtension></extensions>
            <trkseg><trkpt lat="0" lon="0"><speed>1.5</speed></trkpt><trkpt lat="1" lon="1"/></trkseg>
          </trk>
          <trk>
            <extensions><gpxx:TrackExtension><gpxx:DisplayColor>Transparent</gpxx:DisplayColor></gpxx:TrackExtension></extensions>
            <trkseg><trkpt lat="0" lon="0"/><trkpt lat="1" lon="1"/></trkseg>
          </trk>
        </gpx>"#,
    );
    let tracks = role(&value, "track");
    assert_eq!(tracks[0]["properties"]["stroke"], "#006400");
    assert_eq!(tracks[1]["properties"]["stroke"], "#e8590c");
}

#[test]
fn empty_documents_have_no_features() {
    let value = convert(r#"<gpx version="1.1"><trk><trkseg/></trk><rte/></gpx>"#);
    assert_eq!(value, json!({"type": "FeatureCollection", "features": []}));
}

#[test]
fn invalid_documents_are_errors() {
    for (text, message) in [
        ("<gpx", "invalid GPX"),
        ("<kml/>", "root element must be <gpx>"),
        (
            "<gpx>\n<wpt lon=\"1\"/></gpx>",
            "<wpt> on line 2 has no lat",
        ),
        (
            r#"<gpx><trk><trkseg><trkpt lat="x" lon="1"/></trkseg></trk></gpx>"#,
            r#"lat="x", not a number"#,
        ),
        (
            r#"<gpx><rte><rtept lat="0" lon="200"/></rte></gpx>"#,
            "longitude -180..180",
        ),
        (r#"<!DOCTYPE gpx [<!ENTITY a "a">]><gpx/>"#, "invalid GPX"),
    ] {
        let err = gpx::to_geojson(text, &Style::default()).unwrap_err();
        assert!(err.to_string().contains(message), "{text}: {err}");
    }
}

#[test]
fn routes_render_dashed_over_a_white_casing() {
    let mut options = Options::new(Bounds::new(-1.0, -1.0, 1.0, 1.0).unwrap(), Basemap::None);
    options.width = 256;
    options.height = Some(256);
    options.style.weight = 4.0;
    options.geojson = Some(
        gpx::to_geojson(
            r#"<gpx>
              <trk><trkseg><trkpt lat="0.5" lon="-0.8"/><trkpt lat="0.5" lon="0.8"/></trkseg></trk>
              <rte><rtept lat="-0.5" lon="-0.8"/><rtept lat="-0.5" lon="0.8"/></rte>
            </gpx>"#,
            &options.style,
        )
        .unwrap(),
    );
    let view = Viewport::new(&options).unwrap();
    let image = render(&options).unwrap();
    let blue = [0x33, 0x88, 0xff];
    let orange = [0xe8, 0x59, 0x0c];

    // The track is solid along its length, with white casing beside it.
    let (x0, y) = view.point(-0.6, 0.5, 1);
    let (x1, _) = view.point(0.6, 0.5, 1);
    let y = y.round() as u32;
    for x in x0 as u32..x1 as u32 {
        assert_eq!(rgb(&image, x, y), blue, "track at {x}");
    }
    assert_eq!(rgb(&image, x0 as u32, y - 3), [255, 255, 255]);

    // The route alternates between dashes and white gaps.
    let (x0, y) = view.point(-0.6, -0.5, 1);
    let (x1, _) = view.point(0.6, -0.5, 1);
    let y = y.round() as u32;
    let samples: Vec<_> = (x0 as u32..x1 as u32).map(|x| rgb(&image, x, y)).collect();
    let dashes = samples.iter().filter(|color| **color == orange).count();
    let gaps = samples
        .iter()
        .filter(|color| **color == [255, 255, 255])
        .count();
    assert!(dashes > 20 && gaps > 20, "{dashes} dash, {gaps} gap pixels");
    let changes = samples
        .windows(2)
        .filter(|pair| (pair[0] == orange) != (pair[1] == orange))
        .count();
    assert!(changes >= 6, "{changes} transitions");

    // Start and end markers are lettered circles in the path color.
    let (x, y) = view.point(-0.8, 0.5, 1);
    let ring = rgb(&image, x as u32 + 8, y as u32);
    assert_eq!(ring, blue);
}

#[test]
fn invalid_dash_arrays_are_errors() {
    for dash in [
        json!([]),
        json!([1]),
        json!([1, 2, 3]),
        json!([0, 0]),
        json!([-1, 2]),
        json!("4 4"),
        json!([1, 1, 1, 1, 1, 1, 1, 1, 1, 1]),
    ] {
        let mut options = Options::new(Bounds::new(-1.0, -1.0, 1.0, 1.0).unwrap(), Basemap::None);
        options.width = 64;
        options.geojson = Some(json!({
            "type": "Feature",
            "properties": {"stroke-dasharray": dash},
            "geometry": {"type": "LineString", "coordinates": [[0, 0], [1, 1]]}
        }));
        let err = render(&options).unwrap_err();
        assert!(
            err.to_string().contains("stroke-dasharray"),
            "{dash}: {err}"
        );
    }
}

#[test]
fn cli_frames_gpx_and_combines_it_with_geojson() {
    let result = cli(&[
        "--gpx",
        "examples/berlin.gpx",
        "--basemap",
        "none",
        "--width",
        "400",
        "-o",
        "-",
    ]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let gpx_only = Pixmap::decode_png(&result.stdout).unwrap();
    assert_eq!(gpx_only.width(), 400);

    let result = cli(&[
        "--gpx",
        "examples/berlin.gpx",
        "--geojson",
        "examples/berlin.geojson",
        "--style",
        "examples/berlin-style.json",
        "--basemap",
        "none",
        "--width",
        "400",
        "-o",
        "-",
    ]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let combined = Pixmap::decode_png(&result.stdout).unwrap();
    assert_ne!(combined.data(), gpx_only.data());
}

#[test]
fn cli_reports_gpx_errors_with_the_file() {
    let path = std::env::temp_dir().join(format!("mapshoot-bad-{}.gpx", std::process::id()));
    std::fs::write(&path, "<gpx><wpt lat=\"1\"/></gpx>").unwrap();
    let file = path.to_str().unwrap();
    let result = cli(&["--gpx", file, "--basemap", "none", "-o", "-"]);
    assert!(!result.status.success());
    let message = String::from_utf8_lossy(&result.stderr);
    assert!(message.contains(&format!("--gpx {file}")), "{message}");
    assert!(message.contains("has no lon"), "{message}");

    std::fs::write(&path, "<gpx/>").unwrap();
    let result = cli(&["--gpx", file, "--basemap", "none", "-o", "-"]);
    assert!(!result.status.success());
    let message = String::from_utf8_lossy(&result.stderr);
    assert!(message.starts_with("mapshoot: --gpx:"), "{message}");
    assert!(message.contains("--padding"), "{message}");
    std::fs::remove_file(path).unwrap();
}
