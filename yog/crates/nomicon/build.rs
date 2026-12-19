//! Build script for the `nomicon` binary.

use std::env;
use std::fs;
use std::path::PathBuf;

use lightningcss::stylesheet::ParserOptions;
use lightningcss::stylesheet::PrinterOptions;
use lightningcss::stylesheet::StyleSheet;
use rootcause::report;

const ASSETS_DIR: &str = "assets";

fn main() -> rootcause::Result<()> {
    println!("cargo:rerun-if-changed=assets/style.css");

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR")?);
    let css_raw_path = manifest_dir.join(ASSETS_DIR).join("style.css");
    let css_raw = fs::read_to_string(&css_raw_path)?;

    let css_minified_path = manifest_dir.join(ASSETS_DIR).join("style.min.css");
    let css_minified = minify_css(&css_raw)?;

    fs::write(&css_minified_path, css_minified)?;

    Ok(())
}

/// Minifies raw CSS source into an optimized string.
///
/// # Errors
/// - CSS parsing or printing fails.
fn minify_css(css_code: &str) -> rootcause::Result<String> {
    let sheet = StyleSheet::parse(
        css_code,
        ParserOptions {
            filename: "style.css".into(),
            error_recovery: true,
            ..Default::default()
        },
    )
    .map_err(|error| report!("Error parsing CSS").attach(error.to_string()))?;

    Ok(sheet
        .to_css(PrinterOptions {
            minify: true,
            ..Default::default()
        })
        .map_err(|error| report!("Error printing CSS").attach(error.to_string()))?
        .code)
}
