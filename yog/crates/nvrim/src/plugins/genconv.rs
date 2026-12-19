//! General conversions helpers for the current Visual selection.
//!
//! Provides a namespaced [`Dictionary`] exposing selection conversion
//! functionality (RGB to HEX and date/time to chrono parse code).

use std::str::Split;

use jiff::Timestamp;
use jiff::civil::Date;
use jiff::civil::DateTime;
use jiff::civil::Time;
use jiff::tz::Offset;
use nvim_oxi::Dictionary;
use rootcause::prelude::ResultExt;
use rootcause::report;
use strum::EnumIter;
use strum::IntoEnumIterator;
use ytil_noxi::buffer;
use ytil_noxi::notify;
use ytil_noxi::vim_ui_select;
use ytil_noxi::visual_selection;

/// Namespaced dictionary of general conversion helpers.
///
/// Entries:
/// - `"convert_selection"`: wraps [`convert_selection`] and converts the active Visual selection using a user-selected
///   conversion option.
pub fn dict() -> Dictionary {
    dict! {
        "convert_selection": fn_from!(convert_selection),
    }
}

/// Converts the current visual selection using a user-chosen conversion option.
///
/// Prompts the user (via [`ytil_noxi::vim_ui_select::open`]) to select a conversion
/// option, then applies the conversion to the selected text in place.
///
/// Returns early if:
/// - No active Visual selection is detected.
/// - The user cancels the prompt.
/// - The conversion fails (an error is reported via [`ytil_noxi::notify::error`]).
/// - Writing the converted text back to the buffer fails (an error is reported via [`ytil_noxi::notify::error`]).
///
/// # Errors
/// Errors from [`ytil_noxi::vim_ui_select::open`] are reported via [`ytil_noxi::notify::error`]
/// using the direct display representation of [`rootcause::Report`].
/// Conversion errors are also reported similarly.
///
/// # Notes
/// Currently supports single-line selections; multiline could be added later.
fn convert_selection(_: ()) {
    let Some(selection) = visual_selection::get(()) else {
        return;
    };

    let opts = ConversionOption::iter();

    let callback = {
        let opts = opts.clone();

        move |choice_idx| {
            let Some(opt) = opts.get(choice_idx) else { return };

            let Ok(transformed_line) = opt
                    // Conversion should work only with 1 single line but maybe multiline could be
                    // supported at some point.
                    .convert(&selection.lines().to_vec().join("\n"))
                    .inspect_err(|err| {
                        notify::error(format!(
                            "error setting lines of buffer | start={:#?} end={:#?} error={err:#?}",
                            selection.start(),
                            selection.end()
                        ));
                    })
            else {
                return;
            };

            buffer::replace_text_and_notify_if_error(&selection, vec![transformed_line]);
        }
    };

    if let Err(err) = vim_ui_select::open(opts, &[("prompt", "Select conversion ")], callback, None) {
        notify::error(format!("error converting selection | error={err:#?}"));
    }
}

/// Enum representing available conversion options.
#[derive(strum::Display, EnumIter)]
enum ConversionOption {
    /// Converts RGB color values to hexadecimal format.
    #[strum(to_string = "RGB to HEX")]
    RgbToHex,
    /// Converts date/time strings to chrono `parse_from_str` code.
    #[strum(to_string = "Datetime formatted strings to chrono parse_from_str code")]
    DateTimeStrToChronoParseFromStr,
    #[strum(to_string = "Unix timestamp to ISO 8601 date time")]
    UnixTimestampToIso8601,
}

impl ConversionOption {
    pub fn convert(&self, selection: &str) -> rootcause::Result<String> {
        match self {
            Self::RgbToHex => rgb_to_hex(selection),
            Self::DateTimeStrToChronoParseFromStr => date_time_str_to_chrono_parse_from_str(selection),
            Self::UnixTimestampToIso8601 => unix_timestamp_to_iso_8601_date_time(selection),
        }
    }
}

/// Converts an RGB string to a hexadecimal color code.
///
/// Expects an input in the format of [`u8`] R, G, B values.
/// Whitespaces around components are trimmed.
///
/// # Errors
/// Returns an error if the input format is invalid or components cannot be parsed as u8.
fn rgb_to_hex(input: &str) -> rootcause::Result<String> {
    fn u8_color_code_from_rgb_split(rgb: &mut Split<'_, char>, color: &str) -> rootcause::Result<u8> {
        let s = rgb.next().ok_or_else(|| report!("Missing color component {color}"))?;

        Ok(s.trim()
            .parse::<u8>()
            .context("cannot parse str as u8 color code")
            .attach_with(|| format!("str={s:?}"))?)
    }

    let mut rgb_split = input.split(',');
    let r = u8_color_code_from_rgb_split(&mut rgb_split, "R")?;
    let g = u8_color_code_from_rgb_split(&mut rgb_split, "G")?;
    let b = u8_color_code_from_rgb_split(&mut rgb_split, "B")?;

    Ok(format!("#{r:02x}{g:02x}{b:02x}"))
}

/// Converts a date/time string to the appropriate chrono `parse_from_str` code snippet.
///
/// Attempts to parse the input with various chrono types and formats:
/// - `DateTime` with offset
/// - `NaiveDateTime`
/// - `NaiveDate`
/// - `NaiveTime`
///
/// # Errors
/// Returns an error if the input cannot be parsed with any supported format.
fn date_time_str_to_chrono_parse_from_str(input: &str) -> rootcause::Result<String> {
    if Timestamp::strptime("%d-%m-%Y,%H:%M:%S%:z", input).is_ok() {
        return Ok(format!(
            r#"DateTime::parse_from_str("{input}", "%d-%m-%Y,%H:%M:%S%Z").unwrap()"#
        ));
    }

    if DateTime::strptime("%d-%m-%Y,%H:%M:%S", input).is_ok() {
        return Ok(format!(
            r#"NaiveDateTime::parse_from_str("{input}", "%d-%m-%Y,%H:%M:%S").unwrap()"#
        ));
    }

    if Date::strptime("%d-%m-%Y", input).is_ok() {
        return Ok(format!(r#"NaiveDate::parse_from_str("{input}", "%d-%m-%Y").unwrap()"#));
    }

    if Time::strptime("%H:%M:%S", input).is_ok() {
        return Ok(format!(r#"NaiveTime::parse_from_str("{input}", "%H:%M:%S").unwrap()"#));
    }

    Err(report!("Cannot get chrono parse_from_str for supplied input").attach(format!("input={input:?}")))
}

fn unix_timestamp_to_iso_8601_date_time(input: &str) -> rootcause::Result<String> {
    let timestamp = input
        .parse::<i64>()
        .context("cannot convert input to i64")
        .attach_with(|| format!("input={input:?}"))?;

    let dt = Timestamp::from_second(timestamp)
        .map_err(|_| report!("Cannot convert timestamp to DateTime<Utc>"))
        .attach_with(|| format!("timestamp={timestamp}"))?;

    Ok(dt.display_with_offset(Offset::UTC).to_string())
}

#[cfg(test)]
mod tests {
    use rstest::rstest;
    use test_that::prelude::*;

    use super::*;

    #[rstest]
    #[case::red("255,0,0", "#ff0000")]
    #[case::red_with_spaces(" 255 , 0 , 0 ", "#ff0000")]
    #[case::black("0,0,0", "#000000")]
    #[case::white("255,255,255", "#ffffff")]
    #[case::red_with_extra_component("255,0,0,123", "#ff0000")]
    fn test_rgb_to_hex_when_valid_rgb_returns_hex(#[case] input: &str, #[case] expected: &str) {
        assert_that!(rgb_to_hex(input), ok(eq(expected)));
    }

    #[rstest]
    #[case::empty_input("", "cannot parse str as u8 color code")]
    #[case::single_component("0", "missing color component G")]
    #[case::two_components("255,0", "missing color component B")]
    #[case::out_of_range_red("256,0,0", "cannot parse str as u8 color code")]
    #[case::invalid_green("255,abc,0", "cannot parse str as u8 color code")]
    #[case::invalid_blue("255,0,def", "cannot parse str as u8 color code")]
    fn test_rgb_to_hex_when_invalid_input_returns_error(#[case] input: &str, #[case] expected_ctx: &str) {
        assert_that!(
            (rgb_to_hex(input)).map(|_| ()),
            err(result_of!(
                |err: &rootcause::Report| err.format_current_context().to_string(),
                eq(expected_ctx)
            ))
        );
    }

    #[rstest]
    #[case::datetime_with_offset(
        "25-12-2023,14:30:45+00:00",
        r#"DateTime::parse_from_str("25-12-2023,14:30:45+00:00", "%d-%m-%Y,%H:%M:%S%Z").unwrap()"#
    )]
    #[case::naive_datetime(
        "25-12-2023,14:30:45",
        r#"NaiveDateTime::parse_from_str("25-12-2023,14:30:45", "%d-%m-%Y,%H:%M:%S").unwrap()"#
    )]
    #[case::naive_date("25-12-2023", r#"NaiveDate::parse_from_str("25-12-2023", "%d-%m-%Y").unwrap()"#)]
    #[case::naive_time("14:30:45", r#"NaiveTime::parse_from_str("14:30:45", "%H:%M:%S").unwrap()"#)]
    fn test_date_time_str_to_chrono_parse_from_str_when_valid_input_returns_correct_code(
        #[case] input: &str,
        #[case] expected: &str,
    ) {
        assert_that!(date_time_str_to_chrono_parse_from_str(input), ok(eq(expected)));
    }

    #[test]
    fn test_date_time_str_to_chrono_parse_from_str_when_invalid_input_returns_error() {
        assert_that!(
            (date_time_str_to_chrono_parse_from_str("invalid")).map(|_| ()),
            err(result_of!(
                |err: &rootcause::Report| err.format_current_context().to_string(),
                eq("cannot get chrono parse_from_str for supplied input")
            ))
        );
    }

    #[test]
    fn test_unix_timestamp_to_iso_8601_date_time_when_epoch_returns_rfc_3339_offset() {
        assert_that!(
            unix_timestamp_to_iso_8601_date_time("0"),
            ok(eq("1970-01-01T00:00:00+00:00"))
        );
    }

    #[rstest]
    #[case::non_numeric_input("abc", "cannot convert input to i64")]
    #[case::empty_input("", "cannot convert input to i64")]
    fn test_unix_timestamp_to_iso_8601_date_time_when_invalid_input_returns_error(
        #[case] input: &str,
        #[case] expected_ctx: &str,
    ) {
        assert_that!(
            (unix_timestamp_to_iso_8601_date_time(input)).map(|_| ()),
            err(result_of!(
                |err: &rootcause::Report| err.format_current_context().to_string(),
                eq(expected_ctx)
            ))
        );
    }
}
