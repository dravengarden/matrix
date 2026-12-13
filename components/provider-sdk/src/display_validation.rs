use super::*;
pub(super) fn validate_display(display: &ProviderDisplay) -> Result<()> {
    for (name, value) in [
        ("display name", &display.name),
        ("vendor", &display.vendor),
        ("summary", &display.summary),
    ] {
        ensure!(
            !value.trim().is_empty() && value.len() <= 512,
            "invalid {name}"
        );
    }
    validate_color(&display.accent, "accent color")?;
    validate_color(&display.secondary_accent, "secondary accent color")?;
    validate_id(&display.logo_asset, "logo asset")?;
    validate_id(&display.icon_asset, "icon asset")
}

pub(super) fn validate_view_box(value: &str) -> Result<()> {
    let values: Vec<_> = value
        .split_ascii_whitespace()
        .map(str::parse::<f64>)
        .collect::<std::result::Result<_, _>>()
        .context("vector asset viewBox is invalid")?;
    ensure!(
        values.len() == 4
            && values.iter().all(|value| value.is_finite())
            && values[2] > 0.0
            && values[3] > 0.0,
        "vector asset viewBox is invalid"
    );
    Ok(())
}

pub(super) fn validate_vector_gradient(gradient: &VectorGradient) -> Result<()> {
    for coordinate in [
        gradient.x1_percent,
        gradient.y1_percent,
        gradient.x2_percent,
        gradient.y2_percent,
    ] {
        ensure!(
            (-100..=200).contains(&coordinate),
            "vector gradient coordinate is out of bounds"
        );
    }
    ensure!(
        (2..=8).contains(&gradient.stops.len()),
        "vector gradient stop count is invalid"
    );
    let mut previous = None;
    for stop in &gradient.stops {
        ensure!(
            stop.offset_percent <= 100,
            "vector gradient stop is out of bounds"
        );
        if let Some(previous) = previous {
            ensure!(
                stop.offset_percent >= previous,
                "vector gradient stops are not ordered"
            );
        }
        validate_color(&stop.color, "vector gradient stop color")?;
        previous = Some(stop.offset_percent);
    }
    Ok(())
}

pub(super) fn validate_vector_path(value: &str) -> Result<()> {
    ensure!(
        !value.trim().is_empty()
            && value.len() <= 65_536
            && value.bytes().all(|byte| {
                byte.is_ascii_digit()
                    || byte.is_ascii_whitespace()
                    || matches!(
                        byte,
                        b'M' | b'm'
                            | b'Z'
                            | b'z'
                            | b'L'
                            | b'l'
                            | b'H'
                            | b'h'
                            | b'V'
                            | b'v'
                            | b'C'
                            | b'c'
                            | b'S'
                            | b's'
                            | b'Q'
                            | b'q'
                            | b'T'
                            | b't'
                            | b'A'
                            | b'a'
                            | b'E'
                            | b'e'
                            | b'+'
                            | b'-'
                            | b'.'
                            | b','
                    )
            }),
        "vector asset path is invalid"
    );
    Ok(())
}

pub(super) fn validate_color(value: &str, label: &str) -> Result<()> {
    ensure!(
        value.len() == 7
            && value.starts_with('#')
            && value[1..].bytes().all(|byte| byte.is_ascii_hexdigit()),
        "invalid {label}"
    );
    Ok(())
}
