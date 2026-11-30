//! GPX 1.0 and 1.1 to GeoJSON conversion.
//!
//! The result is an ordinary GeoJSON FeatureCollection with simplestyle
//! properties, so GPX shares framing, projection, and drawing with GeoJSON
//! overlays. Features are emitted in drawing order:
//!
//! 1. a white casing under every track and route, so lines read on any basemap;
//! 2. tracks as solid lines and routes as dashed lines, one color per path;
//! 3. route points between the first and the last as small dots;
//! 4. waypoints, drawn with the global point style;
//! 5. `B` (end) and `A` (start) markers for every track and route.
//!
//! Track segments stay separate lines: a gap between segments is lost signal
//! or a paused recording, and joining them would draw a path nobody took.
//! Every feature carries a `gpx` property naming its role (`casing`, `track`,
//! `route`, `route-point`, `waypoint`, `start`, `end`).

use crate::{Result, Style, coordinate, error};
use roxmltree::{Document, Node};
use serde_json::{Map, Value, json};

/// Width added to the line weight for the white casing, in logical pixels.
pub const CASING_WIDTH: f32 = 4.0;
const CASING_COLOR: &str = "#ffffff";
/// Colors for the second and later paths; the first uses the style color.
const PALETTE: &[&str] = &[
    "#e8590c", "#2f9e44", "#ae3ec9", "#1098ad", "#f08c00", "#d6336c",
];

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Track,
    Route,
}

struct GpxPath {
    kind: Kind,
    lines: Vec<Vec<[f64; 2]>>,
    color: Option<&'static str>,
}

/// Convert a GPX document to a GeoJSON FeatureCollection.
///
/// `style.color` colors the first track (or the first route without tracks) and `style.weight` sets the
/// line width of all of them; later paths take colors from a fixed palette
/// unless they carry a Garmin `DisplayColor` extension. Elements are matched
/// by local name, so GPX 1.0, 1.1, and namespaced extensions all work.
/// Documents with a DTD are rejected.
pub fn to_geojson(text: &str, style: &Style) -> Result<Value> {
    let document = Document::parse(text).map_err(|err| error(format!("invalid GPX: {err}")))?;
    let root = document.root_element();
    if root.tag_name().name() != "gpx" {
        return Err(error("invalid GPX: the root element must be <gpx>"));
    }
    let mut paths = Vec::new();
    let mut waypoints = Vec::new();
    for child in root.children().filter(Node::is_element) {
        match child.tag_name().name() {
            "wpt" => waypoints.push(waypoint(&document, child)?),
            "trk" => {
                let mut lines = Vec::new();
                for segment in elements(child, "trkseg") {
                    lines.push(points(&document, segment, "trkpt")?);
                }
                paths.push(GpxPath {
                    kind: Kind::Track,
                    lines,
                    color: display_color(child),
                });
            }
            "rte" => paths.push(GpxPath {
                kind: Kind::Route,
                lines: vec![points(&document, child, "rtept")?],
                color: display_color(child),
            }),
            _ => {}
        }
    }

    // Tracks are the subject of most files, so they take colors first: the
    // first track gets the style color even when a route precedes it.
    paths.sort_by_key(|path| path.kind == Kind::Route);
    let weight = f64::from(style.weight);
    let colors: Vec<String> = paths
        .iter()
        .enumerate()
        .map(|(index, path)| match (path.color, index) {
            (Some(color), _) => color.to_string(),
            (None, 0) => style.color.clone(),
            (None, index) => PALETTE[(index - 1) % PALETTE.len()].to_string(),
        })
        .collect();
    let mut features = Vec::new();
    if weight > 0.0 {
        for path in &paths {
            if let Some(geometry) = multi_line(&path.lines) {
                features.push(feature(
                    "casing",
                    geometry,
                    json!({
                        "stroke": CASING_COLOR,
                        "stroke-opacity": 1,
                        "stroke-width": weight + f64::from(CASING_WIDTH),
                    }),
                ));
            }
        }
    }
    for (path, color) in paths.iter().zip(&colors) {
        let Some(geometry) = multi_line(&path.lines) else {
            continue;
        };
        let mut properties = json!({ "stroke": color });
        if path.kind == Kind::Route && weight > 0.0 {
            // Round caps grow each dash by the line weight, so a gap of three
            // weights leaves a visible gap of two.
            properties["stroke-dasharray"] = json!([weight * 3.0, weight * 3.0]);
        }
        let role = match path.kind {
            Kind::Track => "track",
            Kind::Route => "route",
        };
        features.push(feature(role, geometry, properties));
    }
    for (path, color) in paths.iter().zip(&colors) {
        if path.kind != Kind::Route {
            continue;
        }
        let points = &path.lines[0];
        if points.len() > 2 {
            features.push(feature(
                "route-point",
                json!({"type": "MultiPoint", "coordinates": &points[1..points.len() - 1]}),
                json!({"marker-color": color, "marker-size": "small"}),
            ));
        }
    }
    features.extend(waypoints);
    for (path, color) in paths.iter().zip(&colors) {
        let mut all = path.lines.iter().flatten();
        let Some(start) = all.next() else {
            continue;
        };
        // The end marker goes first so the start stays visible on a loop.
        if let Some(end) = all.next_back() {
            features.push(endpoint("end", "B", *end, color));
        }
        features.push(endpoint("start", "A", *start, color));
    }
    Ok(json!({"type": "FeatureCollection", "features": features}))
}

fn elements<'a, 'input>(
    node: Node<'a, 'input>,
    name: &'static str,
) -> impl Iterator<Item = Node<'a, 'input>> {
    node.children()
        .filter(move |child| child.is_element() && child.tag_name().name() == name)
}

fn points(document: &Document, parent: Node, name: &'static str) -> Result<Vec<[f64; 2]>> {
    elements(parent, name)
        .map(|point| position(document, point))
        .collect()
}

fn position(document: &Document, node: Node) -> Result<[f64; 2]> {
    let line = document.text_pos_at(node.range().start).row;
    let name = node.tag_name().name();
    let number = |attribute: &str| -> Result<f64> {
        let value = node.attribute(attribute).ok_or_else(|| {
            error(format!(
                "invalid GPX: <{name}> on line {line} has no {attribute}"
            ))
        })?;
        value.trim().parse::<f64>().map_err(|_| {
            error(format!(
                "invalid GPX: <{name}> on line {line} has {attribute}={value:?}, not a number"
            ))
        })
    };
    let lon = number("lon")?;
    let lat = number("lat")?;
    coordinate(lon, lat)
        .map_err(|err| error(format!("invalid GPX: <{name}> on line {line}: {err}")))?;
    Ok([lon, lat])
}

fn waypoint(document: &Document, node: Node) -> Result<Value> {
    let mut properties = Map::new();
    if let Some(name) = elements(node, "name").next().and_then(|name| name.text()) {
        properties.insert("name".into(), name.trim().into());
    }
    Ok(feature(
        "waypoint",
        json!({"type": "Point", "coordinates": position(document, node)?}),
        Value::Object(properties),
    ))
}

fn multi_line(lines: &[Vec<[f64; 2]>]) -> Option<Value> {
    // A single position is not a line; it still gets a start marker.
    let lines: Vec<_> = lines.iter().filter(|line| line.len() >= 2).collect();
    (!lines.is_empty()).then(|| json!({"type": "MultiLineString", "coordinates": lines}))
}

fn endpoint(role: &str, symbol: &str, at: [f64; 2], color: &str) -> Value {
    feature(
        role,
        json!({"type": "Point", "coordinates": at}),
        json!({"marker-color": color, "marker-size": "large", "marker-symbol": symbol}),
    )
}

fn feature(role: &str, geometry: Value, mut properties: Value) -> Value {
    properties["gpx"] = role.into();
    json!({"type": "Feature", "properties": properties, "geometry": geometry})
}

/// Garmin `DisplayColor` from the path's own `<extensions>`, if any.
fn display_color(node: Node) -> Option<&'static str> {
    let name = elements(node, "extensions")
        .flat_map(|extensions| extensions.descendants())
        .find(|child| child.is_element() && child.tag_name().name() == "DisplayColor")?
        .text()?
        .trim();
    Some(match name {
        "Black" => "#000000",
        "DarkRed" => "#8b0000",
        "DarkGreen" => "#006400",
        "DarkYellow" => "#b8860b",
        "DarkBlue" => "#00008b",
        "DarkMagenta" => "#8b008b",
        "DarkCyan" => "#008b8b",
        "LightGray" => "#d3d3d3",
        "DarkGray" => "#a9a9a9",
        "Red" => "#ff0000",
        "Green" => "#00ff00",
        "Yellow" => "#ffff00",
        "Blue" => "#0000ff",
        "Magenta" => "#ff00ff",
        "Cyan" => "#00ffff",
        "White" => "#ffffff",
        // `Transparent` and unknown names keep the default color.
        _ => return None,
    })
}
