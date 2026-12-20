use std::fmt::Debug;
use std::fmt::Display;
use std::fmt::Formatter;
use std::io::Cursor;
use std::rc::Rc;
use std::sync::Arc;

use rootcause::report;
use skim::CaseMatching;
use skim::MatchEngine;
use skim::MatchEngineFactory;
use skim::MatchRange;
use skim::MatchResult;
use skim::Skim;
use skim::SkimItem;
use skim::SkimItemReceiver;
use skim::SkimOutput;
use skim::options::SkimOptions;
use skim::prelude;
use skim::prelude::Action;
use skim::prelude::SkimItemReader;
use skim::prelude::SkimItemReaderOption;
use tokio::task;

use crate::preview;
use crate::preview::IndexedSkimItem;
use crate::preview::SearchCorpus;

/// Provides a minimal interactive multi-select prompt.
///
/// Returns [`Option::None`] if no items are provided, the user cancels, or no items are selected.
/// Matching uses `search_text`, while rendering uses `display_text`.
///
/// # Errors
/// - [`skim`] fails to initialize or run.
pub fn minimal_multi_select<T, D, S>(
    items: Vec<T>,
    display_text: D,
    search_text: S,
) -> rootcause::Result<Option<Vec<T>>>
where
    D: FnMut(&T) -> String,
    S: FnMut(&T) -> String,
{
    minimal_multi_select_internal(
        items,
        display_text,
        |_| None,
        false,
        SelectionSearch::<_, fn(&T) -> Arc<[String]>>::Text(search_text),
    )
}

/// Provides an interactive multi-select prompt with a preview for each item.
///
/// Returns [`Option::None`] if no items are provided, the user cancels, or no items are selected.
/// Matching uses `search_text`, while rendering uses `display_text` and `preview_text`.
///
/// # Errors
/// - [`skim`] fails to initialize or run.
pub fn minimal_multi_select_with_preview<T, D, P, S>(
    items: Vec<T>,
    display_text: D,
    mut preview_text: P,
    search_text: S,
) -> rootcause::Result<Option<Vec<T>>>
where
    D: FnMut(&T) -> String,
    P: FnMut(&T) -> String,
    S: FnMut(&T) -> String,
{
    minimal_multi_select_internal(
        items,
        display_text,
        |item| Some(preview_text(item)),
        true,
        SelectionSearch::<_, fn(&T) -> Arc<[String]>>::Text(search_text),
    )
}

/// Provides a preview picker that searches complete preloaded file contents.
///
/// Matching uses case-insensitive literal substrings of `search_files` only.
/// File texts are neither normalized nor truncated. Visible labels are display-only.
/// Shared file contents avoid copying the corpus when creating picker rows.
///
/// # Errors
/// Returns an error if Skim cannot initialize or run.
pub fn minimal_multi_select_with_raw_search<T, D, P, S>(
    items: Vec<T>,
    display_text: D,
    mut preview_text: P,
    search_files: S,
) -> rootcause::Result<Option<Vec<T>>>
where
    D: FnMut(&T) -> String,
    P: FnMut(&T) -> String,
    S: FnMut(&T) -> Arc<[String]>,
{
    minimal_multi_select_internal(
        items,
        display_text,
        |item| Some(preview_text(item)),
        true,
        SelectionSearch::<fn(&T) -> String, _>::Raw(search_files),
    )
}

/// Minimal interactive single-select returning [`Option::None`] if `items` is empty or the user cancels.
///
/// # Errors
/// - [`skim`] fails to initialize or run.
pub fn minimal_select<T: Display>(items: Vec<T>) -> rootcause::Result<Option<T>> {
    if items.is_empty() {
        return Ok(None);
    }

    let (output, display_texts) = run_skim_prompt(&items, select_options(false, false))?;

    if output.is_abort || output.selected_items.is_empty() {
        return Ok(None);
    }

    let index = output
        .selected_items
        .first()
        .and_then(|mi| {
            let output_text = mi.item.output();

            display_texts.iter().position(|t| *t == *output_text)
        })
        .ok_or_else(|| report!("Failed to recover selected item index"))?;

    items
        .into_iter()
        .nth(index)
        .map(Some)
        .ok_or_else(|| report!("Selected index out of bounds").attach(format!("index={index}")))
}

/// Displays a text input prompt with the given message, allowing cancellation via `Esc` / `Ctrl-C`.
///
/// # Errors
/// - [`skim`] fails to initialize or run.
pub fn text_prompt(message: &str) -> rootcause::Result<Option<String>> {
    let Some(output) = run_simple_prompt(simple_prompt_options(message, "3").build(), "")? else {
        return Ok(None);
    };

    let query = output.query.trim().to_owned();

    if query.is_empty() { Ok(None) } else { Ok(Some(query)) }
}

/// Displays a yes/no selection prompt.
///
/// # Errors
/// - [`skim`] fails to initialize or run.
pub fn yes_no_select(title: &str) -> rootcause::Result<Option<bool>> {
    let options = simple_prompt_options(title, "10%");

    let Some(output) = run_simple_prompt(options.build(), "Yes\nNo")? else {
        return Ok(None);
    };

    if output.selected_items.is_empty() {
        return Ok(None);
    }

    let selected_text = output.selected_items.first().map(|mi| mi.item.output().into_owned());

    Ok(Some(selected_text.as_deref() == Some("Yes")))
}

/// Require exactly one selected item.
///
/// # Errors
/// - More than one item is selected.
/// - No items are selected.
pub fn require_single<'a, T>(selected: &'a [T], item_name_plural: &str) -> rootcause::Result<&'a T> {
    let [item] = selected else {
        return Err(report!("Expected exactly one selection")
            .attach(format!("item_name_plural={item_name_plural}"))
            .attach(format!("selected_count={}", selected.len())));
    };

    Ok(item)
}

/// Returns an item derived from CLI args or asks the user to select one.
///
/// Priority order:
/// 1. Tries to find the first CLI arg (by predicate) mapping to an existing item via `item_find_by_arg`.
/// 2. Falls back to interactive selection ([`minimal_select`]).
///
/// # Errors
/// - A CLI argument matches predicate but no corresponding item is found.
/// - The interactive selection fails (see [`minimal_select`]).
pub fn get_item_from_cli_args_or_select<'a, CAS, O, OBA, OF>(
    cli_args: &'a [String],
    mut cli_arg_selector: CAS,
    items: Vec<O>,
    item_find_by_arg: OBA,
) -> rootcause::Result<Option<O>>
where
    O: Clone + Debug + Display,
    CAS: FnMut(&(usize, &String)) -> bool,
    OBA: Fn(&'a str) -> OF,
    OF: FnMut(&O) -> bool + 'a,
{
    let Some((_, cli_arg)) = cli_args.iter().enumerate().find(|x| cli_arg_selector(x)) else {
        return minimal_select(items);
    };

    let mut item_find = item_find_by_arg(cli_arg);

    Ok(Some(items.iter().find(|x| item_find(*x)).cloned().ok_or_else(
        || report!("Missing item matching CLI arg").attach(format!("cli_arg={cli_arg} items={items:#?}")),
    )?))
}

fn minimal_multi_select_internal<T, D, P, S, R>(
    items: Vec<T>,
    mut display_text: D,
    mut preview_text: P,
    has_preview: bool,
    mut search: SelectionSearch<S, R>,
) -> rootcause::Result<Option<Vec<T>>>
where
    D: FnMut(&T) -> String,
    P: FnMut(&T) -> Option<String>,
    S: FnMut(&T) -> String,
    R: FnMut(&T) -> Arc<[String]>,
{
    if items.is_empty() {
        return Ok(None);
    }

    let normalize = |value: &str| value.split_whitespace().collect::<Vec<_>>().join(" ");
    let display_texts: Vec<String> = items.iter().map(|item| normalize(&display_text(item))).collect();
    let display_items = preview::build_ansi_display_items(&display_texts)?;

    let skim_items: Vec<Arc<dyn SkimItem>> = items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let display_item = Arc::clone(display_items.get(index)?);
            let visible_match_text = display_item.text().into_owned();

            let search_corpus = match &mut search {
                SelectionSearch::Text(search_text) => {
                    let hidden_search = normalize(&search_text(item));

                    let text = if hidden_search.is_empty() || hidden_search == visible_match_text {
                        visible_match_text.clone()
                    } else {
                        format!("{visible_match_text} {hidden_search}")
                    };

                    SearchCorpus::VisiblePrefix(text)
                }
                SelectionSearch::Raw(search_files) => SearchCorpus::RawFiles(search_files(item)),
            };

            Some(Arc::new(IndexedSkimItem {
                output: index.to_string(),
                display_item,
                visible_text: visible_match_text,
                preview_text: preview_text(item),
                search_corpus,
            }) as Arc<dyn SkimItem>)
        })
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| report!("Missing ANSI display item while building skim rows"))?;

    let (tx_items, rx_items) = prelude::unbounded();

    tx_items
        .send(skim_items)
        .map_err(|e| report!("Failed to queue skim items").attach(e.to_string()))?;

    drop(tx_items);

    let mut options = select_options(true, has_preview);

    let engine_factory: Rc<dyn MatchEngineFactory> = match search {
        SelectionSearch::Text(_) => skim::matcher::Matcher::create_engine_factory_with_builder(&options).0,
        SelectionSearch::Raw(_) => Rc::new(LiteralSearchEngineFactory::new(&mut options)),
    };

    let output = run_skim_with_matcher(options, rx_items, engine_factory)?;

    if output.is_abort || output.selected_items.is_empty() {
        return Ok(None);
    }

    let mut selected_indices: Vec<usize> = output
        .selected_items
        .iter()
        .filter_map(|mi| mi.item.output().parse().ok())
        .collect();

    selected_indices.sort_unstable();
    selected_indices.dedup();

    let mut indexed_items: Vec<Option<T>> = items.into_iter().map(Some).collect();

    let selected: Vec<T> = selected_indices
        .into_iter()
        .filter_map(|i| indexed_items.get_mut(i).and_then(Option::take))
        .collect();

    if selected.is_empty() {
        Ok(None)
    } else {
        Ok(Some(selected))
    }
}

enum SelectionSearch<S, R> {
    Text(S),
    Raw(R),
}

struct LiteralSearchEngineFactory {
    inner: Rc<dyn MatchEngineFactory>,
}

impl LiteralSearchEngineFactory {
    fn new(options: &mut SkimOptions) -> Self {
        // This bypasses Skim's extended query operators. Escaping happens when
        // creating each query engine, preserving literal spaces and punctuation.
        options.regex = true;
        options.case = CaseMatching::Ignore;

        // Rotating modes rebuilds Skim's matcher and would discard raw-file filtering.
        for actions in options.keymap.values_mut() {
            actions.retain(|action| !matches!(action, Action::RotateMode));
        }

        let (inner, _) = skim::matcher::Matcher::create_engine_factory_with_builder(options);

        Self { inner }
    }
}

impl MatchEngineFactory for LiteralSearchEngineFactory {
    fn create_engine_with_case(&self, query: &str, _case: CaseMatching) -> Box<dyn MatchEngine> {
        self.inner
            .create_engine_with_case(&regex::escape(query), CaseMatching::Ignore)
    }
}

struct SearchCorpusEngineFactory {
    inner: Rc<dyn MatchEngineFactory>,
}

impl SearchCorpusEngineFactory {
    fn new(inner: Rc<dyn MatchEngineFactory>) -> Self {
        Self { inner }
    }
}

impl MatchEngineFactory for SearchCorpusEngineFactory {
    fn create_engine_with_case(&self, query: &str, case: CaseMatching) -> Box<dyn MatchEngine> {
        Box::new(SearchCorpusEngine {
            inner: self.inner.create_engine_with_case(query, case),
        })
    }
}

struct SearchCorpusEngine {
    inner: Box<dyn MatchEngine>,
}

impl Display for SearchCorpusEngine {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.inner)
    }
}

impl MatchEngine for SearchCorpusEngine {
    fn match_item(&self, item: &dyn SkimItem) -> Option<MatchResult> {
        let Some(item) = item.as_any().downcast_ref::<preview::IndexedSkimItem>() else {
            return self.inner.match_item(item);
        };

        let mut result = match &item.search_corpus {
            SearchCorpus::VisiblePrefix(text) => {
                let mut result = self.inner.match_item(text)?;
                result.matched_range = clip_match_range(result.matched_range, item);

                return Some(result);
            }
            SearchCorpus::RawFiles(files) if files.is_empty() => self.inner.match_item(&String::new())?,
            SearchCorpus::RawFiles(files) => files.iter().find_map(|text| self.inner.match_item(text))?,
        };

        // Raw-file offsets do not refer to characters in the visible summary.
        result.matched_range = MatchRange::Chars(Vec::new());

        Some(result)
    }
}

fn clip_match_range(match_range: MatchRange, item: &preview::IndexedSkimItem) -> MatchRange {
    let visible_char_len = item.visible_text.chars().count();
    let visible_byte_len = item.visible_text.len();

    match match_range {
        MatchRange::Chars(indices) => {
            MatchRange::Chars(indices.into_iter().filter(|index| *index < visible_char_len).collect())
        }
        MatchRange::CharRange(start, end) => {
            if start >= visible_char_len {
                MatchRange::Chars(Vec::new())
            } else {
                MatchRange::CharRange(start, end.min(visible_char_len))
            }
        }
        MatchRange::ByteRange(start, end) => {
            if start >= visible_byte_len {
                MatchRange::Chars(Vec::new())
            } else {
                MatchRange::ByteRange(start, end.min(visible_byte_len))
            }
        }
    }
}

fn run_skim_with_matcher(
    options: SkimOptions,
    source: SkimItemReceiver,
    engine_factory: Rc<dyn MatchEngineFactory>,
) -> rootcause::Result<SkimOutput> {
    let (_, rank_builder) = skim::matcher::Matcher::create_engine_factory_with_builder(&options);

    let matcher = skim::matcher::Matcher::builder(Rc::new(SearchCorpusEngineFactory::new(engine_factory)))
        .case(options.case)
        .rank_builder(rank_builder)
        .build();

    let mut skim =
        Skim::init(options, Some(source)).map_err(|e| report!("Failed to initialize skim").attach(e.to_string()))?;

    skim.app_mut().matcher = matcher;
    skim.start();

    if skim.should_enter() {
        skim.init_tui()
            .map_err(|e| report!("Failed to initialize the skim TUI").attach(e.to_string()))?;

        let task = async {
            skim.enter().await.map_err(|e| e.to_string())?;
            skim.run().await.map_err(|e| e.to_string())?;

            Ok::<(), String>(())
        };

        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            task::block_in_place(|| handle.block_on(task)).map_err(|e| report!("Failed to run skim").attach(e))?;
        } else {
            tokio::runtime::Runtime::new()
                .map_err(|e| report!("Failed to create tokio runtime").attach(e.to_string()))?
                .block_on(task)
                .map_err(|e| report!("Failed to run skim").attach(e))?;
        }
    }

    Ok(skim.output())
}

/// Runs [`skim`] with plain-text `input` lines and returns [`Option::None`] on abort.
fn run_simple_prompt(options: SkimOptions, input: &str) -> rootcause::Result<Option<SkimOutput>> {
    let skim_items = SkimItemReader::default().of_bufread(Cursor::new(input.to_owned()));

    let output =
        Skim::run_with(options, Some(skim_items)).map_err(|e| report!("Failed to run skim").attach(e.to_string()))?;

    if output.is_abort {
        return Ok(None);
    }

    Ok(Some(output))
}

/// Feeds display-text items into [`skim`] via [`SkimItemReader`] and returns the selection output
/// alongside the original display texts for index recovery.
fn run_skim_prompt<T: Display>(items: &[T], options: SkimOptions) -> rootcause::Result<(SkimOutput, Vec<String>)> {
    let display_texts: Vec<String> = items.iter().map(ToString::to_string).collect();
    let input = display_texts.join("\n");
    let reader_options = SkimItemReaderOption::from_options(&options);
    let skim_items = SkimItemReader::new(reader_options).of_bufread(Cursor::new(input));

    let output =
        Skim::run_with(options, Some(skim_items)).map_err(|e| report!("Failed to run skim").attach(e.to_string()))?;

    Ok((output, display_texts))
}

/// Lightweight prompt options with a visible prompt string and fixed height.
fn simple_prompt_options(prompt: &str, height: &str) -> SkimOptions {
    let mut options = base_skim_options();
    options.height = height.into();
    options.prompt = format!("{prompt} ");

    options
}

/// Shared [`SkimOptions`] base: reverse layout, no info line, accept/abort keybindings,
/// input-order preserved during filtering.
fn base_skim_options() -> SkimOptions {
    let mut options = SkimOptions::default();
    options.reverse = true;
    options.no_info = true;
    options.exact = true;
    options.no_sort = true;
    options.cycle = true;
    options.bind = vec!["enter:accept".into(), "esc:abort".into(), "ctrl-c:abort".into()];

    options
}

/// Configures [`SkimOptions`] for single or multi-select mode with ANSI support.
fn select_options(multi: bool, has_preview: bool) -> SkimOptions {
    let mut options = base_skim_options();
    options.multi = multi;
    options.ansi = true;
    options.no_info = false;
    options.inline_info = true;
    options.height = "40%".into();

    if has_preview {
        preview::configure_options(&mut options);
    }

    if multi {
        options
            .bind
            .extend(["ctrl-e:toggle".into(), "ctrl-a:toggle-all".into()]);
    }

    options.build()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rstest::rstest;
    use skim::MatchRange;
    use skim::binds::parse_key;
    use skim::prelude::Action;
    use test_that::prelude::*;

    use super::*;

    #[test]
    fn test_raw_search_options_when_configured_preserve_matcher_without_changing_legacy_modes() {
        let mut raw_options = select_options(true, true);
        let legacy_options = select_options(true, true);

        let _factory = LiteralSearchEngineFactory::new(&mut raw_options);

        let raw_rotates = raw_options
            .keymap
            .values()
            .flatten()
            .any(|action| matches!(action, Action::RotateMode));

        let legacy_rotates = legacy_options
            .keymap
            .values()
            .flatten()
            .any(|action| matches!(action, Action::RotateMode));

        assert_eq!((raw_rotates, legacy_rotates), (false, true));
    }

    #[rstest::rstest]
    #[case("late-token", true)]
    #[case("needle.[*]", true)]
    #[case("needle.any", false)]
    #[case("!literal", true)]
    #[case("!absent", false)]
    #[case("^caret", true)]
    #[case("^absent", false)]
    #[case("dollar$", true)]
    #[case("'quote", true)]
    #[case("a  b", true)]
    #[case("a b", false)]
    #[case(r"\n", true)]
    #[case("\n", false)]
    #[case("café", true)]
    #[case("display-only", false)]
    #[case("preview-only", false)]
    #[case("", true)]
    fn test_raw_file_matching_when_query_has_literal_text_matches_only_raw_contents(
        #[case] query: &str,
        #[case] expected: bool,
    ) {
        let text = format!(
            r#"{{"tool_output":"Needle.[*] !literal ^caret dollar$ 'quote a  b CAFÉ \n {}late-token"}}"#,
            "x".repeat(300_000),
        );

        let item = raw_item(vec![text]);
        let engine = raw_engine(query);

        let actual = engine.match_item(&item);

        assert_eq!(actual.is_some(), expected);

        if let Some(result) = actual {
            // Skim owns ranking; raw offsets must never highlight summary characters.
            assert!(matches!(result.matched_range, MatchRange::Chars(indices) if indices.is_empty()));
        }
    }

    #[rstest::rstest]
    #[case("beta", true)]
    #[case("alpha\nbeta", false)]
    #[case("alphabeta", false)]
    fn test_raw_file_matching_when_session_has_multiple_files_preserves_file_boundaries(
        #[case] query: &str,
        #[case] expected: bool,
    ) {
        let item = raw_item(vec!["alpha".to_owned(), "beta".to_owned()]);
        let engine = raw_engine(query);

        let actual = engine.match_item(&item);

        assert_eq!(actual.is_some(), expected);
    }

    #[rstest::rstest]
    #[case("", true)]
    #[case("display-only", false)]
    fn test_raw_file_matching_when_corpus_is_empty_uses_only_query_text(#[case] query: &str, #[case] expected: bool) {
        let item = raw_item(Vec::new());
        let engine = raw_engine(query);

        let actual = engine.match_item(&item);

        assert_eq!(actual.is_some(), expected);
    }

    #[rstest::rstest]
    #[case("display-only", true)]
    #[case("hidden", true)]
    #[case("preview-only", false)]
    fn test_legacy_matching_when_visible_prefix_is_used_preserves_visible_and_hidden_search(
        #[case] query: &str,
        #[case] expected: bool,
    ) {
        let mut item = raw_item(Vec::new());
        item.search_corpus = SearchCorpus::VisiblePrefix("display-only hidden".to_owned());
        let (factory, _) = skim::matcher::Matcher::create_engine_factory_with_builder(&base_skim_options());
        let factory = SearchCorpusEngineFactory::new(factory);
        let engine = factory.create_engine_with_case(query, CaseMatching::Ignore);

        let actual = engine.match_item(&item);

        assert_eq!(actual.is_some(), expected);
    }

    #[test]
    fn test_require_single_returns_only_item() {
        let selected = vec![1];

        assert_that!(super::require_single(&selected, "items"), ok(points_to(eq(1))));
    }

    #[test]
    fn test_require_single_errors_for_multiple_items() {
        let selected = vec![1, 2];

        assert_that!(
            (super::require_single(&selected, "items")).map(|_| ()),
            err(displays_as(contains_substring("Expected exactly one selection")))
        );
    }

    #[rstest]
    fn test_select_options_when_preview_is_requested_configures_a_preview_pane() {
        let options = crate::interactive::select_options(true, true);

        assert_that!(options.preview.as_deref(), eq(Some("")));
        assert_that!(options.preview_window.direction, eq(skim::tui::Direction::Right));
        assert_that!(options.preview_window.wrap, eq(true));
        assert_that!(
            options.keymap.get(&parse_key("ctrl-d").unwrap()),
            eq(Some(&vec![Action::PreviewPageDown(1)]))
        );
        assert_that!(
            options.keymap.get(&parse_key("ctrl-u").unwrap()),
            eq(Some(&vec![Action::PreviewPageUp(1)]))
        );
    }

    #[test]
    fn test_clip_match_range_char_indices_hides_hidden_only_match() {
        let item = crate::interactive::preview::IndexedSkimItem {
            output: "3".to_owned(),
            display_item: Arc::new("visible value next".to_owned()),
            visible_text: "visible value next".to_owned(),
            preview_text: None,
            search_corpus: crate::interactive::SearchCorpus::VisiblePrefix(
                "visible value next hidden value".to_owned(),
            ),
        };

        assert_that!(
            super::clip_match_range(MatchRange::Chars(vec![20, 21]), &item),
            matches_pattern!(MatchRange::Chars(is_empty()))
        );
    }

    fn raw_engine(query: &str) -> Box<dyn MatchEngine> {
        let factory = LiteralSearchEngineFactory::new(&mut base_skim_options());
        let factory = SearchCorpusEngineFactory::new(Rc::new(factory));

        factory.create_engine_with_case(query, CaseMatching::Respect)
    }

    fn raw_item(files: Vec<String>) -> IndexedSkimItem {
        IndexedSkimItem {
            output: "0".to_owned(),
            display_item: Arc::new("display-only".to_owned()),
            visible_text: "display-only".to_owned(),
            preview_text: Some("preview-only".to_owned()),
            search_corpus: SearchCorpus::RawFiles(files.into()),
        }
    }
}
