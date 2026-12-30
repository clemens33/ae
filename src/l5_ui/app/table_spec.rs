//! Frozen acceptance cases of slice apptable: a wide table is readable.
//! Oracle: the brief (wrap inside the lane, never below 6 cells, then a list;
//! nothing is lost; links and styles stay), the pair's contract and lead's
//! ruling that 240 cells bound the drawn row. Never the code.
use ratatui_core::buffer::{Buffer, Cell};
use ratatui_core::layout::{Position, Rect};

use super::lanemd_app_spec::{app, click, frame, paths, said};
use super::markdown::{self, Budget, Marks, Opts, Rendered};
use super::{Mouse, MouseKind};
use crate::event_text::cell;

/// The narrowest column the brief allows.
const FLOOR: usize = 6;
/// The widths the brief names.
const LANES: [usize; 5] = [160, 100, 80, 60, 40];

/// Five columns, 125 cells without a wrap: it fits only the widest lane.
const STEPS: [&[&str]; 4] = [
    &["#", "Slice", "What changes for a person", "Owner", "State"],
    &[
        "1",
        "apptext",
        "A draft survives a restart, a session change and a refused send",
        "the text pair",
        "waits for the green run",
    ],
    &[
        "2",
        "appneeds",
        "An open question stays on top until it is answered",
        "the needs pair",
        "done",
    ],
    &[
        "3",
        "apptable",
        "Words wrap inside their own column",
        "nobody",
        "next",
    ],
];

/// Six columns, far over 240 cells without a wrap.
const RISKS: [&[&str]; 3] = [
    &["Risk", "Cause", "Effect", "Signal", "Answer", "Weight"],
    &[
        "The wrapped cells take more rows than the source took before",
        "Every column is narrow in a small window and most cells hold a sentence",
        "A long report needs more scrolling than a short one of the same words",
        "The fold line under the turn counts many more lines than expected",
        "Make the window wider or open the file in the reader with the key r",
        "medium",
    ],
    &[
        "Internationalization",
        "one-word",
        "Uncharacteristically long words",
        "none",
        "cut between two characters",
        "low",
    ],
];

/// `table` as Markdown, with `rule` under its heading row.
fn source_of(table: &[&[&str]], rule: &str) -> String {
    let line = |row: &&[&str]| format!("| {} |\n", row.join(" | "));
    let head: String = table.iter().take(1).map(line).collect();
    let body: String = table.iter().skip(1).map(line).collect();
    let columns = table.first().map_or(0, |row| row.len());
    format!("{head}|{}\n{body}", format!("{rule}|").repeat(columns))
}

fn cells(text: &str) -> usize {
    text.chars().map(cell).sum()
}

fn squeezed(text: &str) -> String {
    text.split_whitespace().collect()
}

fn texts(r: &Rendered) -> Vec<&str> {
    (0..r.rows()).filter_map(|row| r.text(row)).collect()
}

fn dump(r: &Rendered) -> String {
    texts(r).join("\n")
}

/// What holds for every render: no control character, no row over the width
/// (a width below 8 may overflow, as the reader always could), every drawn
/// cell charged, and source lines that never run back.
fn render(source: &str, width: usize) -> Rendered {
    let r = markdown::render(source, width);
    let mut last = 0;
    let mut drawn = 0;
    for (row, text) in texts(&r).iter().enumerate() {
        assert!(!text.chars().any(char::is_control), "{text:?}");
        assert!(
            cells(text) <= width.max(8),
            "row {row} is {} cells at {width}: {text:?}",
            cells(text)
        );
        assert!(r.line_of(row) >= last, "row {row} runs back in the source");
        last = r.line_of(row);
        drawn += cells(text);
    }
    assert!(r.cells() >= drawn, "a drawn cell was not charged");
    r
}

/// The cells each column needs without a wrap.
fn needs(table: &[&[&str]]) -> Vec<usize> {
    let columns = table.first().map_or(0, |row| row.len());
    (0..columns)
        .map(|at| table.iter().map(|row| cells(row[at])).max().unwrap_or(0))
        .collect()
}

/// A grid of these columns: two blanks and a border each, and one border more.
fn grid_width(columns: &[usize]) -> usize {
    columns.iter().sum::<usize>() + 3 * columns.len() + 1
}

fn is_line(text: &str) -> bool {
    let text = text.trim();
    text.contains('-') && text.chars().all(|ch| matches!(ch, '-' | '|' | '+' | ' '))
}

/// The padded cells of a drawn grid row, between its borders.
fn padded(text: &str) -> Vec<&str> {
    let inner = text
        .trim()
        .strip_prefix('|')
        .and_then(|rest| rest.strip_suffix('|'))
        .unwrap_or_else(|| panic!("no grid row: {text:?}"));
    inner.split('|').collect()
}

/// A drawn grid that shrank: for each table row, the pieces of each column.
fn records(r: &Rendered, columns: usize) -> Vec<Vec<Vec<String>>> {
    let mut out = vec![vec![Vec::new(); columns]];
    for text in texts(r) {
        if is_line(text) {
            out.push(vec![Vec::new(); columns]);
            continue;
        }
        let row = padded(text);
        assert_eq!(row.len(), columns, "{text:?} in\n{}", dump(r));
        let record = out.last_mut().unwrap_or_else(|| unreachable!());
        for (pieces, piece) in record.iter_mut().zip(row) {
            if !piece.trim().is_empty() {
                pieces.push(piece.trim().to_owned());
            }
        }
    }
    out
}

/// The grid of `table` at `width`, shrunk: rules 2, 3 and 4 of the contract.
fn shrunk(r: &Rendered, table: &[&[&str]], width: usize) {
    let need = needs(table);
    let drawn = records(r, need.len());
    assert_eq!(
        drawn.len(),
        table.len(),
        "one line of - between two table rows at {width}\n{}",
        dump(r)
    );
    let first = texts(r)[0];
    let got: Vec<usize> = padded(first)
        .iter()
        .map(|cell| cells(cell).saturating_sub(2))
        .collect();
    for text in texts(r).into_iter().filter(|text| !is_line(text)) {
        let row: Vec<usize> = padded(text).iter().map(|c| cells(c) - 2).collect();
        assert_eq!(row, got, "a column keeps its width\n{}", dump(r));
    }
    let widest = got.iter().copied().max().unwrap_or(0);
    for (at, (&got, &need)) in got.iter().zip(&need).enumerate() {
        assert!(got <= need && got >= need.min(FLOOR), "column {at}: {got}");
        assert!(
            got == need || got + 1 >= widest,
            "column {at} gave cells and a wider one did not at {width}\n{}",
            dump(r)
        );
    }
    assert!(
        grid_width(&got) + need.len() >= width,
        "the lane is used at {width}: {got:?}"
    );
    for (row, record) in table.iter().zip(&drawn) {
        for (at, (cell, pieces)) in row.iter().zip(record).enumerate() {
            assert_eq!(pieces.concat(), squeezed_pieces(cell, pieces), "{at}");
            for word in cell.split_whitespace().filter(|w| cells(w) <= got[at]) {
                assert!(
                    pieces.iter().any(|p| p.split(' ').any(|w| w == word)),
                    "{word:?} fits its column and stays whole at {width}\n{}",
                    dump(r)
                );
            }
        }
    }
}

/// `cell` as its pieces must spell it: the blanks a wrap dropped are gone.
fn squeezed_pieces(cell: &str, pieces: &[String]) -> String {
    let mut rest = cell;
    let mut out = String::new();
    for piece in pieces {
        rest = rest.trim_start_matches(' ');
        let Some(tail) = rest.strip_prefix(piece.as_str()) else {
            return format!("{out}<{piece:?} is not next in {rest:?}>");
        };
        out.push_str(piece);
        rest = tail;
    }
    if rest.trim().is_empty() {
        out
    } else {
        format!("{out}<{rest:?} is lost>")
    }
}

/// The list of `table`: rule 5 for a table without empty cells.
fn listed(r: &Rendered, table: &[&[&str]], width: usize) {
    assert!(
        !texts(r).iter().any(|text| text.contains('|')),
        "a list has no border at {width}\n{}",
        dump(r)
    );
    let mut lines: Vec<Vec<String>> = vec![Vec::new()];
    for text in texts(r) {
        if text.is_empty() {
            lines.push(Vec::new());
            continue;
        }
        let block = lines.last_mut().unwrap_or_else(|| unreachable!());
        if let Some(more) = text.strip_prefix("  ") {
            assert!(!more.starts_with(' '), "a long line hangs by 2: {text:?}");
            let line = block.last_mut();
            line.unwrap_or_else(|| panic!("a block starts at the edge: {text:?}"))
                .push_str(&squeezed(more));
        } else {
            block.push(squeezed(text));
        }
    }
    let want: Vec<Vec<String>> = table[1..]
        .iter()
        .map(|row| {
            let pairs = table[0].iter().zip(row.iter());
            pairs
                .map(|(head, value)| squeezed(&format!("{head}: {value}")))
                .collect()
        })
        .collect();
    assert_eq!(lines, want, "at {width}\n{}", dump(r));
}

/// `table` at `width`, in the form the brief gives it there.
fn readable(table: &[&[&str]], width: usize) {
    let need = needs(table);
    let least: Vec<usize> = need.iter().map(|n| *n.min(&FLOOR)).collect();
    let r = render(&source_of(table, ":---"), width);
    assert_eq!((r.notes(), r.refusal()), (0, None), "at {width}");
    assert!(!dump(&r).contains(":--"), "raw at {width}\n{}", dump(&r));
    if grid_width(&need) <= width.min(markdown::MAX_TABLE_WIDTH) {
        assert_eq!(r.rows(), table.len(), "a table that fits is as before");
        for (row, text) in table.iter().zip(texts(&r)) {
            let got: Vec<&str> = padded(text).iter().map(|c| c.trim()).collect();
            assert_eq!(got, *row, "at {width}");
        }
    } else if grid_width(&least) <= width.min(markdown::MAX_TABLE_WIDTH) {
        shrunk(&r, table, width.min(markdown::MAX_TABLE_WIDTH));
    } else {
        listed(&r, table, width);
    }
}

#[test]
fn the_words_of_each_cell_are_complete_and_in_order_at_the_named_widths() {
    for width in LANES {
        readable(&STEPS, width);
        readable(&RISKS, width);
    }
}

#[test]
fn a_row_takes_the_words_that_fit_and_only_a_long_word_is_cut() {
    let table: [&[&str]; 2] = [
        &["Alpha1", "Remark", "Third1"],
        &["one", "aa bbb cccc abcdefghijklmnopqrstuvwx dd", "two"],
    ];
    let source = source_of(&table, ":---");
    // Columns of 6, 10 and 6 cells: `cccc` does not fit beside `aa bbb`.
    let grid = render(&source, 32);
    let rows: Vec<&str> = texts(&grid).into_iter().filter(|t| !is_line(t)).collect();
    assert_eq!(
        rows,
        [
            "| Alpha1 | Remark     | Third1 |",
            "| one    | aa bbb     | two    |",
            "|        | cccc       |        |",
            "|        | abcdefghij |        |",
            "|        | klmnopqrst |        |",
            "|        | uvwx dd    |        |",
        ]
    );
    // One cell less than the least grid of 28: the long word fits a line here.
    assert_eq!(
        texts(&render(&source, 27)),
        [
            "Alpha1: one",
            "Remark: aa bbb cccc",
            "  abcdefghijklmnopqrstuvwx",
            "  dd",
            "Third1: two",
        ]
    );
    let long: [&[&str]; 2] = [&["Remark", "Third1"], &["aa abcdefghijklmnop dd", "two"]];
    assert_eq!(
        texts(&render(&source_of(&long, ":---"), 12)),
        ["Remark: aa", "  abcdefghij", "  klmnop dd", "Third1: two",]
    );
}

#[test]
fn every_width_of_a_window_gives_a_readable_table() {
    for width in 8..=260 {
        readable(&STEPS, width);
        readable(&RISKS, width);
    }
    for width in 0..8 {
        let r = render(&source_of(&STEPS, "---"), width);
        assert!(r.rows() > 0 && r.refusal().is_none(), "at {width}");
    }
}

#[test]
fn a_column_never_goes_below_six_cells_and_one_cell_less_gives_the_list() {
    let row: &[&str] = &["abcdefghij", "klmnopqrst", "uvwxyzabcd"];
    let narrow: &[&str] = &["7", "klmnopqrst", "uvwxyzabcd"];
    // 6 + 6 + 6 cells and ten of borders; a column that needs 1 keeps 1.
    for (table, least) in [([row, row], 28), ([narrow, narrow], 23)] {
        let source = source_of(&table, ":---");
        shrunk(&render(&source, least), &table, least);
        listed(&render(&source, least - 1), &table, least - 1);
    }
}

#[test]
fn a_grid_that_fits_gets_no_line_and_a_shrunk_one_gets_it_only_between_rows() {
    let source = source_of(&STEPS, ":---");
    let fits = grid_width(&needs(&STEPS));
    let whole = render(&source, fits);
    assert!(
        !texts(&whole).iter().any(|t| is_line(t)),
        "{}",
        dump(&whole)
    );
    let cut = render(&source, fits - 1);
    let rows = texts(&cut);
    assert_eq!(rows.iter().filter(|t| is_line(t)).count(), STEPS.len() - 1);
    assert!(!is_line(rows[0]) && !is_line(rows[rows.len() - 1]));
    assert!(
        !rows
            .windows(2)
            .any(|two| is_line(two[0]) && is_line(two[1]))
    );
}

#[test]
fn each_piece_keeps_the_alignment_of_its_column() {
    let words = "one three fifteen a seventeen of twenty";
    let r = render(
        &format!("| {words} | {words} | {words} |\n|:---|---:|:---:|\n| x | y | z |\n"),
        46,
    );
    let mut wrapped = 0;
    for text in texts(&r).into_iter().filter(|text| !is_line(text)) {
        let row = padded(text);
        assert_eq!(row.len(), 3, "{}", dump(&r));
        let blanks = |cell: &str| {
            let left = cell.len() - cell.trim_start().len();
            (left, cell.len() - cell.trim_end().len())
        };
        for cell in row.iter().filter(|cell| !cell.trim().is_empty()) {
            assert!(blanks(cell).0 >= 1 && blanks(cell).1 >= 1, "{text:?}");
        }
        if !row[0].trim().is_empty() {
            assert_eq!(blanks(row[0]).0, 1, "left: {text:?}");
        }
        if !row[1].trim().is_empty() {
            assert_eq!(blanks(row[1]).1, 1, "right: {text:?}");
        }
        if !row[2].trim().is_empty() {
            let (left, right) = blanks(row[2]);
            assert!(right == left || right == left + 1, "centre: {text:?}");
        }
        wrapped += 1;
    }
    assert!(wrapped > 3, "the heading row wraps\n{}", dump(&r));
}

/// The marks of every drawn character of `word`'s letters in `r`, where the
/// letters of one cell are found nowhere else.
fn marks_of(r: &Rendered, letter: char) -> Vec<Marks> {
    let mut out = Vec::new();
    for row in 0..r.rows() {
        for (at, ch) in r.text(row).unwrap_or_default().char_indices() {
            if ch == letter {
                out.push(r.marks(row, at));
            }
        }
    }
    out
}

#[test]
fn every_piece_wears_the_style_of_its_words() {
    let body = format!(
        "| **{}** and | `{}` or | [{}](https://x.io/{}) |",
        "z".repeat(15),
        "q".repeat(15),
        "j".repeat(15),
        "w".repeat(15)
    );
    let source = format!("| head | code | links |\n|:---|:---|:---|\n{body}\n");
    let plain = Marks::default();
    let strong = Marks {
        strong: true,
        ..plain
    };
    let code = Marks {
        code: true,
        ..plain
    };
    let link = Marks {
        link: true,
        ..plain
    };
    let target = Marks {
        target: true,
        ..link
    };
    // 28 cells is the narrowest grid, 20 is the list.
    for width in [60, 40, 28, 20] {
        let r = render(&source, width);
        assert!(!dump(&r).contains("**"), "raw at {width}\n{}", dump(&r));
        for (letter, want) in [('z', strong), ('q', code), ('j', link), ('w', target)] {
            let got = marks_of(&r, letter);
            assert_eq!(got.len(), 15, "{letter} at {width}\n{}", dump(&r));
            assert!(got.iter().all(|m| *m == want), "{letter} at {width}");
        }
        for row in 0..r.rows() {
            let text = r.text(row).unwrap_or_default();
            if is_line(text) {
                continue;
            }
            for (at, ch) in text.char_indices().filter(|(_, ch)| *ch == '|') {
                assert_eq!(r.marks(row, at), plain, "{ch} at {width}: {text:?}");
            }
        }
        let and = texts(&r).iter().position(|t| t.contains("and"));
        let row = and.unwrap_or_else(|| panic!("no plain word\n{}", dump(&r)));
        let at = r.text(row).unwrap_or_default().find("and").unwrap_or(0);
        assert_eq!(r.marks(row, at), plain, "the style ends with its words");
    }
}

#[test]
fn wide_characters_wrap_without_a_loss() {
    let first = "表格中的每一个字都必须完整地显示出来";
    let second = "寬度不足時換行";
    let table: [&[&str]; 2] = [&["名称", "说明", "结果"], &[second, first, second]];
    for width in [60, 40, 28, 27, 12] {
        let r = render(&source_of(&table, ":---"), width);
        let all: String = texts(&r).concat();
        assert!(!all.contains(":--"), "raw at {width}\n{}", dump(&r));
        if width >= 28 {
            let drawn = records(&r, 3);
            assert_eq!(drawn[1][1].concat(), first, "at {width}");
            assert_eq!(drawn[1][2].concat(), second, "at {width}");
        } else {
            assert!(squeezed(&all).contains(first), "at {width}\n{}", dump(&r));
        }
    }
}

#[test]
fn the_list_says_an_empty_heading_or_value_in_one_plain_line() {
    let source = "| aaaaaaaaaa | | cccccccccc |\n|:---|:---|:---|\n\
                  | one | two | |\n| | | three |\n";
    // 6 + 3 + 6 cells and ten of borders are 25.
    let r = render(source, 24);
    assert_eq!(
        texts(&r),
        [
            "aaaaaaaaaa: one",
            "two",
            "cccccccccc:",
            "",
            "aaaaaaaaaa:",
            "cccccccccc: three",
        ]
    );
    // A row with nothing to say, not even a heading, is no block.
    let bare = render(
        "| | |\n|:---|:---|\n| | |\n| 1234567890 | 1234567890 |\n",
        18,
    );
    assert_eq!(texts(&bare), ["1234567890", "1234567890"]);
    let head = render("| aaaaaaaaaa | bbbbbbbbbb |\n|:---|:---|\n", 18);
    assert_eq!(texts(&head), ["aaaaaaaaaa", "bbbbbbbbbb"]);
}

#[test]
fn an_empty_cell_stays_empty_in_a_shrunk_grid() {
    let source = "| aaaaaaaaaa | | cccccccccc |\n|:---|:---|:---|\n\
                  | one | two | |\n| | | three |\n";
    let r = render(source, 25);
    let drawn = records(&r, 3);
    assert_eq!(drawn.len(), 3, "{}", dump(&r));
    let words = |row: usize| -> Vec<String> { drawn[row].iter().map(|c| c.concat()).collect() };
    assert_eq!(words(0), ["aaaaaaaaaa", "", "cccccccccc"]);
    assert_eq!(words(1), ["one", "two", ""]);
    assert_eq!(words(2), ["", "", "three"]);
}

#[test]
fn each_drawn_row_keeps_the_source_line_of_its_table_row() {
    let source = format!("intro\n\n{}\nafter\n", source_of(&STEPS, ":---"));
    // `intro` is line 0, the heading row 2, its rule 3, the rows 4, 5 and 6.
    // The last three words of each case stand on a wrapped row.
    for (width, marks) in [
        (
            60,
            [
                ("Slice", 2),
                ("apptext", 4),
                ("appneeds", 5),
                ("apptable", 6),
                ("refused send", 4),
                ("answered", 5),
                ("own column", 6),
            ],
        ),
        (
            30,
            [
                ("#: 1", 4),
                ("Slice: apptext", 4),
                ("#: 2", 5),
                ("#: 3", 6),
                ("  session change", 4),
                ("  until it is", 5),
                ("  Words wrap", 6),
            ],
        ),
    ] {
        let r = render(&source, width);
        let line = |needle: &str| {
            let row = texts(&r).iter().position(|t| t.contains(needle));
            r.line_of(row.unwrap_or_else(|| panic!("no {needle:?}\n{}", dump(&r))))
        };
        for (needle, want) in marks {
            assert_eq!(line(needle), want, "{needle:?} at {width}\n{}", dump(&r));
        }
        assert_eq!(line("after"), 8);
        let rows = texts(&r);
        for row in (1..rows.len()).filter(|row| is_line(rows[*row])) {
            assert_eq!(r.line_of(row), r.line_of(row - 1), "a line ends its row");
        }
        // A jump to the first table row, line 5 for a person, lands on its words.
        let landed = rows[r.row_of(5)];
        assert!(landed.contains("apptext") || landed == "#: 1", "{landed:?}");
        assert_eq!((rows[0], rows[1]), ("intro", ""));
        assert_eq!((rows[rows.len() - 2], rows[rows.len() - 1]), ("", "after"));
    }
}

#[test]
fn a_short_row_keeps_its_own_source_line_for_the_cells_it_leaves_out() {
    let source = "| aaaaaaaaaa | bbbbbbbbbb | cccccccccc |\n|:---|:---|:---|\n\
                  | one |\n| two | x | y |\n";
    // Three columns of six cells and ten of borders are 28.
    let r = render(source, 27);
    let lines: Vec<(&str, usize)> = (0..r.rows())
        .map(|row| (r.text(row).unwrap_or_default(), r.line_of(row)))
        .collect();
    assert_eq!(
        lines,
        [
            ("aaaaaaaaaa: one", 2),
            ("bbbbbbbbbb:", 2),
            ("cccccccccc:", 2),
            ("", 2),
            ("aaaaaaaaaa: two", 3),
            ("bbbbbbbbbb: x", 3),
            ("cccccccccc: y", 3),
        ]
    );
    // A jump to line 4 for a person lands on the words of that line.
    assert_eq!(r.text(r.row_of(4)), Some("aaaaaaaaaa: two"));
}

#[test]
fn a_table_in_a_quote_or_an_item_keeps_its_indent_in_both_forms() {
    let table = source_of(&STEPS, ":---");
    let indented = |by: &str| -> String {
        let lines: Vec<String> = table.lines().map(|line| format!("{by}{line}\n")).collect();
        lines.concat()
    };
    let (quoted, nested) = (indented("> "), indented("  "));
    // Two cells of indent, 1 + 4 * 6 cells and 16 of borders are 43.
    for (source, skip) in [(quoted, 0), (format!("- item\n\n{nested}"), 2)] {
        for width in [62, 43, 42, 32] {
            let r = render(&source, width);
            let rows = &texts(&r)[skip..];
            assert!(!dump(&r).contains(":--"), "raw at {width}\n{}", dump(&r));
            for text in rows.iter().filter(|text| !text.is_empty()) {
                assert!(text.starts_with("  "), "{width}: {text:?}");
            }
            let grid = rows.iter().any(|text| text.starts_with("  | "));
            assert_eq!(grid, width >= 43, "{}", dump(&r));
            let all = squeezed(&rows.concat());
            if !grid {
                assert!(all.contains("State:waitsforthegreenrun"), "{all}");
                assert!(rows.contains(&"  Slice: apptext"), "{}", dump(&r));
            }
        }
    }
}

#[test]
fn two_hundred_and_forty_cells_bound_the_drawn_row_and_not_the_table() {
    let table = |last: usize| {
        let long = "p".repeat(last);
        // 100 + 100 + `last` cells and ten of borders.
        format!(
            "| {} | {} | {long} |\n|:---|:---|:---|\n| a | b | c |\n",
            "x".repeat(100),
            "y".repeat(100)
        )
    };
    let at = render(&table(30), 4096);
    assert_eq!((at.rows(), at.notes()), (2, 0), "240 cells fit");
    for (last, width) in [(31, 4096), (400, 4096), (400, 100)] {
        let r = render(&table(last), width);
        assert_eq!(r.notes(), 0, "{last} at {width}\n{}", dump(&r));
        assert!(!dump(&r).contains(":--"), "{last} at {width}");
        assert!(texts(&r).iter().all(|t| cells(t) <= width.min(240)));
        let count = |letter| dump(&r).matches(letter).count();
        assert_eq!((count('x'), count('y'), count('p')), (100, 100, last));
    }
}

#[test]
fn thirty_two_columns_are_a_list_and_one_more_is_still_raw_after_its_note() {
    let row = |columns: usize, letter: char| -> String {
        let cells: Vec<String> = (0..columns).map(|n| format!(" {letter}{n} |")).collect();
        format!("|{}\n", cells.concat())
    };
    let table = |n: usize| format!("{}|{}\n{}", row(n, 'h'), ":---|".repeat(n), row(n, 'v'));
    let r = render(&table(32), 80);
    let want: Vec<String> = (0..32).map(|n| format!("h{n}: v{n}")).collect();
    assert_eq!(texts(&r), want);
    // 32 columns of six cells need 289: more than a drawn row may have, so the
    // widest window lists them too.
    let wide = table(32).replace('h', "name").replace('v', "value");
    let want: Vec<String> = (0..32).map(|n| format!("name{n}: value{n}")).collect();
    assert_eq!(texts(&render(&wide, 4096)), want);
    let over = render(&table(33), 80);
    assert_eq!(over.notes(), 1);
    assert_eq!(texts(&over)[0], "raw: table has 33 columns (limit 32)");
    assert!(dump(&over).contains(":---|:---"), "its source follows");
}

#[test]
fn a_wrapped_table_past_a_budget_refuses_the_whole_text() {
    let source = format!("intro\n\n{}", source_of(&STEPS, ":---"));
    for width in [60, 30] {
        let all = Budget {
            rows: 1000,
            cells: 100_000,
        };
        let r = markdown::render_with(&source, width, &all, Opts::default());
        assert!(r.refusal().is_none() && r.rows() > 8, "{}", dump(&r));
        for less in [
            Budget {
                rows: r.rows() - 1,
                ..all
            },
            Budget {
                cells: r.cells() - 1,
                ..all
            },
        ] {
            let cut = markdown::render_with(&source, width, &less, Opts::default());
            assert!(cut.refusal().is_some(), "{less:?} at {width}");
            assert_eq!((cut.rows(), cut.cells()), (0, 0), "no part is shown");
        }
        let same = Budget {
            rows: r.rows(),
            cells: r.cells(),
        };
        let fits = markdown::render_with(&source, width, &same, Opts::default());
        assert!(fits.refusal().is_none(), "the exact budget is enough");
    }
}

const FILES: [&str; 4] = [
    "src/l5_ui/app/markdown.rs",
    "docs/reference/contract.md",
    "src/l5_ui/app/lanemd.rs",
    "tests/fixtures/README.md",
];

fn body_with_files() -> String {
    format!(
        "| Step | Where | Why it matters to a person | Also | State |\n\
         |:---|:---|:---|:---|:---|\n\
         | 讀取表格 | {} | the words of a cell stay in order | {} | open |\n\
         | draw | {} | a cut path is still one link | {} | open |\n",
        FILES[0], FILES[1], FILES[2], FILES[3]
    )
}

/// What a person reads in the cells of file link `index`, row by row.
fn drawn_file(a: &super::App, b: &Buffer, index: usize) -> (String, usize) {
    let (mut word, mut rows) = (String::new(), 0);
    for y in 0..b.area.height {
        let before = word.len();
        for x in 0..b.area.width {
            let press = Mouse {
                kind: MouseKind::Click,
                column: x,
                row: y,
            };
            if a.layout.file(press).is_some_and(|h| h.link.index == index) {
                word.push_str(b[(x, y)].symbol());
            }
        }
        rows += usize::from(word.len() > before);
    }
    (word, rows)
}

#[test]
fn a_path_cut_by_a_wrap_is_one_link_in_the_lane_and_every_piece_hits_it() {
    let mut cut = 0;
    for width in [160, 100, 80, 60, 40] {
        let mut a = app(vec![said(&body_with_files())]);
        let b = frame(&mut a, width, 90);
        let shown: String = b.content.iter().map(Cell::symbol).collect();
        assert!(!shown.contains(":---"), "raw in a frame of {width}");
        for (index, path) in FILES.iter().enumerate() {
            let (word, rows) = drawn_file(&a, &b, index);
            assert_eq!(word, *path, "link {index} in a frame of {width}");
            cut += usize::from(rows > 1);
        }
        assert!(
            drawn_file(&a, &b, FILES.len()).0.is_empty(),
            "one link each"
        );
        let want: Vec<String> = FILES.iter().map(|path| format!("/w/{path}")).collect();
        assert_eq!(paths(&mut a), want, "the reader list at {width}");
    }
    assert!(cut > 0, "at least one path is really cut");
}

#[test]
fn a_click_on_each_piece_of_a_cut_path_opens_that_file() {
    let drawn = || {
        let mut a = app(vec![said(&body_with_files())]);
        let b = frame(&mut a, 60, 90);
        (a, b)
    };
    let (a, b) = drawn();
    let mut pieces = Vec::new();
    for y in 0..b.area.height {
        let mut last = None;
        for x in 0..b.area.width {
            let press = Mouse {
                kind: MouseKind::Click,
                column: x,
                row: y,
            };
            let index = a.layout.file(press).map(|hit| hit.link.index);
            if index.is_some() && index != last {
                pieces.extend(index.map(|index| (index, Position::new(x, y))));
            }
            last = index;
        }
    }
    assert!(pieces.len() > FILES.len(), "a path is cut: {pieces:?}");
    for (index, at) in pieces {
        let (mut a, _) = drawn();
        click(&mut a, at);
        assert_eq!(a.reader.index, index, "a press at {at:?}");
        assert_eq!(a.reader.path, format!("/w/{}", FILES[index]));
    }
}

#[test]
fn a_path_in_a_heading_counts_once_for_each_time_the_list_draws_it() {
    let body = "| src/heading.rs | bbbbbbb | ccccccc | ddddddd | eeeeeee |\n\
                |:---|:---|:---|:---|:---|\n\
                | src/one.rs | b | c | d | e |\n| src/two.rs | b | c | d | e |\n";
    // Five columns of six cells need 46, the frame has 40.
    let mut a = app(vec![said(body)]);
    let b = frame(&mut a, 40, 60);
    let want = ["heading", "one", "heading", "two"].map(|name| format!("src/{name}.rs"));
    for (index, path) in want.iter().enumerate() {
        assert_eq!(drawn_file(&a, &b, index).0, *path, "link {index}");
    }
    assert_eq!(paths(&mut a), want.map(|path| format!("/w/{path}")));
}

#[test]
fn a_web_address_cut_by_a_wrap_opens_whole_from_every_piece() {
    let url = "https://example.test/reports/2026/december/table";
    let body = format!(
        "| Name | Address | Remark for the reader |\n|:---|:---|:---|\n\
         | one | {url} | the address is longer than its column |\n"
    );
    for width in [80, 60, 40] {
        let mut a = app(vec![said(&body)]);
        let b = frame(&mut a, width, 60);
        let shown: String = b.content.iter().map(Cell::symbol).collect();
        assert!(!shown.contains(":---"), "raw in a frame of {width}");
        let mut runs: Vec<&super::backend::Run> =
            a.layout.links.iter().filter(|run| run.url == url).collect();
        runs.sort_by_key(|run| (run.y, run.x));
        let mut word = String::new();
        for run in &runs {
            for x in run.x..run.x + run.width {
                word.push_str(b[(x, run.y)].symbol());
            }
        }
        assert_eq!(word, url, "in a frame of {width}");
        assert_eq!(a.layout.links.len(), runs.len(), "and nothing else is one");
    }
}

/// `r` as the reader panel puts it on a screen of `width` cells, a header row
/// above it.
fn panel(r: &Rendered, width: u16) -> Buffer {
    let view = markdown::View {
        path: "/w/r.md",
        line: None,
        lines: &[],
        shown: markdown::Shown::Rendered(r),
        refusal: None,
        top: 0,
        links: 1,
    };
    let height = u16::try_from(r.rows()).unwrap_or(u16::MAX);
    let mut b = Buffer::empty(Rect::new(0, 0, width, height.saturating_add(1)));
    let _ = super::draw::draw_markdown(&view, None, &mut b);
    b
}

/// The columns of row `y` that hold a border on the drawn screen.
fn borders(b: &Buffer, y: u16) -> Vec<u16> {
    (0..b.area.width)
        .filter(|x| b[(*x, y)].symbol() == "|")
        .collect()
}

#[test]
fn the_reader_panel_draws_the_same_table_without_a_border_out_of_line() {
    let r = render(&source_of(&STEPS, ":---"), 60);
    let b = panel(&r, 60);
    let first = borders(&b, 1);
    assert_eq!(first.len(), 6, "{}", dump(&r));
    for (y, text) in (1..b.area.height).zip(texts(&r)) {
        assert!(is_line(text) || borders(&b, y) == first, "{text:?}");
    }
}

// ---------------------------------------------------------------------------
// tablewidth: a table measures text as the screen places it (lead ruling
// ae-20261230T102620Z-0315bb4b). The oracle is the drawn buffer or a row
// counted by hand, never a width function.
// ---------------------------------------------------------------------------

/// Umlauts, dashes, quotes, arrows, emoji, Chinese and combining marks, and
/// two Japanese letters whose mark takes a cell of its own.
const SIGNS: [&[&str]; 4] = [
    &["Größe", "Übersicht für die Prüfung", "Rückgabe →"],
    &["groß – klein", "Ä Ö Ü ß é … „so“ × ° •", "fünf"],
    &[
        "☕ ✅ ⚠\u{fe0f} ⚠",
        "表格 und Wörter in 中文",
        "e\u{301}te\u{301}",
    ],
    &[
        "schön",
        "Die Größe der Übersicht fällt für Österreich größer aus",
        "ja ｶﾞﾊﾟ",
    ],
];

#[test]
fn every_border_stands_in_one_column_of_the_drawn_screen() {
    let source = source_of(&SIGNS, ":---:");
    // The three columns need 12, 55 and 10 cells on the screen, 87 in all.
    for width in 28..=100 {
        let r = markdown::render(&source, width);
        let b = panel(&r, u16::try_from(width).unwrap_or(u16::MAX));
        let first = borders(&b, 1);
        assert_eq!(first.len(), 4, "at {width}\n{}", dump(&r));
        for (y, text) in (1..b.area.height).zip(texts(&r)) {
            assert!(
                is_line(text) || borders(&b, y) == first,
                "at {width}: {text:?}\n{}",
                dump(&r)
            );
        }
        let edge = first.last().map(|x| usize::from(*x) + 1);
        assert_eq!(edge, Some(width.min(87)), "the lane is used\n{}", dump(&r));
        assert_eq!(texts(&r).iter().any(|t| is_line(t)), width < 87);
    }
}

#[test]
fn umlauts_and_dashes_take_one_cell_in_the_choice_of_the_form() {
    // Two columns of 8 cells and seven of borders are 23, of six cells 19.
    let source = "| Größe | Übung |\n|:---|:---|\n| äöüßéàèù | –…→×ÄÖÜé |\n";
    let rows = |width: usize| -> Vec<String> {
        let r = markdown::render(source, width);
        texts(&r).into_iter().map(str::to_owned).collect()
    };
    assert_eq!(
        rows(23),
        ["| Größe    | Übung    |", "| äöüßéàèù | –…→×ÄÖÜé |"]
    );
    for width in [22, 19] {
        assert!(rows(width).iter().any(|text| is_line(text)), "{width}");
    }
    // The budget still charges two cells for each of the 19 other signs.
    assert_eq!(markdown::render(source, 23).cells(), 23 + 23 + 19);
    // The list keeps the older upper bound too: the values go to a new line.
    assert_eq!(rows(18), ["Größe:", "  äöüßéàèù", "Übung:", "  –…→×ÄÖÜé"]);
}

#[test]
fn a_word_with_umlauts_that_fits_its_column_stays_whole() {
    let source = "| Name | Bemerkung |\n|:---|:---|\n\
                  | Größe | für die Übergröße zählt bei Grüße |\n";
    // 5 + 10 cells and seven of borders.
    let r = markdown::render(source, 22);
    let rows: Vec<&str> = texts(&r).into_iter().filter(|t| !is_line(t)).collect();
    assert_eq!(
        rows,
        [
            "| Name  | Bemerkung  |",
            "| Größe | für die    |",
            "|       | Übergröße  |",
            "|       | zählt bei  |",
            "|       | Grüße      |",
        ]
    );
}

#[test]
fn padding_right_and_centre_counts_an_umlaut_as_one_cell() {
    let source = "| Größe | Ärger |\n|---:|:---:|\n| ü | ö |\n| – | „ß“ |\n";
    assert_eq!(
        texts(&markdown::render(source, 40)),
        [
            "| Größe | Ärger |",
            "|     ü |   ö   |",
            "|     – |  „ß“  |",
        ]
    );
}

#[test]
fn a_wrap_never_parts_a_sign_from_what_is_joined_to_it() {
    let coder = "👩\u{200d}💻";
    let accent = "e\u{301}";
    let source = format!(
        "| Zeichen | Akzente |\n|:---|:---|\n| {} | {} |\n",
        coder.repeat(9),
        accent.repeat(20)
    );
    for width in 19..=26 {
        let r = markdown::render(&source, width);
        let (mut signs, mut letters) = (0, 0);
        for text in texts(&r).into_iter().filter(|text| !is_line(text)) {
            let row = padded(text);
            assert_eq!(row.len(), 2, "at {width}\n{}", dump(&r));
            if row[0].contains('👩') || row[0].contains('💻') {
                assert_eq!(row[0].replace(coder, "").trim(), "", "at {width}");
                signs += row[0].matches(coder).count();
            }
            if row[1].contains('\u{301}') {
                assert_eq!(row[1].replace(accent, "").trim(), "", "at {width}");
                letters += row[1].matches(accent).count();
            }
        }
        assert_eq!((signs, letters), (9, 20), "at {width}\n{}", dump(&r));
        let b = panel(&r, u16::try_from(width).unwrap_or(u16::MAX));
        let first = borders(&b, 1);
        for (y, text) in (1..b.area.height).zip(texts(&r)) {
            assert!(is_line(text) || borders(&b, y) == first, "{text:?}");
        }
    }
}

#[test]
fn a_line_break_written_as_a_reference_is_a_space() {
    let source = format!(
        "x&#10;y\n\n| Name | Text |\n|:---|:---|\n| a&#10;{} | b&#xA;ü |\n",
        "ä".repeat(20)
    );
    for width in 8..=60 {
        let r = markdown::render(&source, width);
        let all = texts(&r).concat();
        assert!(!all.contains(char::is_control), "at {width}: {all:?}");
        assert_eq!(all.matches('ä').count(), 20, "at {width}\n{}", dump(&r));
        assert_eq!(texts(&r)[0], "x y");
    }
}

#[test]
fn a_sign_wider_than_its_column_is_cut_and_not_lost() {
    // Ten leading Korean letters are one sign for the screen, 20 cells wide.
    let sign = "\u{1100}".repeat(10);
    let source = format!("| Zeichen | Bedeutung |\n|:---|:---|\n| {sign} | ein Zeichen |\n");
    for width in 19..=37 {
        let r = markdown::render(&source, width);
        let count = dump(&r).matches('\u{1100}').count();
        assert_eq!(count, 10, "at {width}\n{}", dump(&r));
        let b = panel(&r, u16::try_from(width).unwrap_or(u16::MAX));
        let first = borders(&b, 1);
        assert_eq!(first.len(), 3, "at {width}\n{}", dump(&r));
        for (y, text) in (1..b.area.height).zip(texts(&r)) {
            assert!(is_line(text) || borders(&b, y) == first, "{text:?}");
        }
    }
}

#[test]
fn a_wide_sign_that_starts_with_a_space_is_cut_and_not_lost() {
    // The marks join the space before them: one sign, 11 cells wide.
    let marks = "\u{FF9E}".repeat(10);
    let source = format!("| Zeichen | Bedeutung |\n|:---|:---|\n| abc {marks} | ein Zeichen |\n");
    for width in 19..=37 {
        let r = markdown::render(&source, width);
        assert!(r.refusal().is_none(), "at {width}: {} rows", r.rows());
        let count = dump(&r).matches('\u{FF9E}').count();
        assert_eq!(count, 10, "at {width}\n{}", dump(&r));
        let b = panel(&r, u16::try_from(width).unwrap_or(u16::MAX));
        let first = borders(&b, 1);
        assert_eq!(first.len(), 3, "at {width}\n{}", dump(&r));
        for (y, text) in (1..b.area.height).zip(texts(&r)) {
            assert!(is_line(text) || borders(&b, y) == first, "{text:?}");
        }
    }
}

#[test]
fn the_chat_lane_draws_the_same_borders_in_line() {
    for width in [100, 80, 60] {
        let mut a = app(vec![said(&source_of(&SIGNS, ":---"))]);
        let b = frame(&mut a, width, 90);
        let rows: Vec<Vec<u16>> = (0..b.area.height)
            .map(|y| borders(&b, y))
            .filter(|row| !row.is_empty())
            .collect();
        assert!(rows.len() >= SIGNS.len(), "a grid in a frame of {width}");
        assert_eq!(rows[0].len(), 4, "in a frame of {width}");
        assert!(rows.iter().all(|row| *row == rows[0]), "{width}: {rows:?}");
    }
}
