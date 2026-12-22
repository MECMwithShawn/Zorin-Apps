//! The QA script behind `--type-text`, `--run-commands` and `--exit-after-commands`:
//! a deterministic way to drive the real window without xdotool.
//!
//! `--type-text "Hello\nworld"` types through the same path as the keyboard (egui text
//! events; `\n` is an Enter key, `\t` a Tab key). `--run-commands "bold;style:Heading 1"`
//! runs `;`-separated steps after the typing:
//!
//! | Step | Effect |
//! |---|---|
//! | `type:<text>` / `text:<text>` | type text (same escapes as `--type-text`) |
//! | `key:<chord>` | a key press, e.g. `key:Enter`, `key:ctrl+shift+Left`, `key:Backspace` |
//! | `enter`, `tab`, `backspace`, `delete`, `left`, `right`, `up`, `down`, `home`, `end` | keys |
//! | `click:<x>,<y>`, `dblclick:<x>,<y>`, `tripleclick:<x>,<y>`, `rclick:<x>,<y>` | mouse at window points |
//! | `wait:<frames>` | let frames pass |
//! | `save:<path>` / `save-as:<path>` | write .docx/.dotx/.txt by extension (`.pdf` exports) |
//! | `export-pdf:<path>` | Export > Create PDF |
//! | `open:<path>` | open a file in this window |
//! | `print` | print to the default printer |
//! | `style:<name>`, `font:<name>`, `size:<pt>`, `align:left\|center\|right\|justify` | formatting |
//! | `zoom:<percent>`, `table:<rows>x<cols>`, `find:<text>`, `replace:<a>=><b>`, `goto:<page>` | ... |
//! | `picture:<path>`, `link:<url>` | insert |
//! | any of the names below | the matching `AppCommand` |

use std::path::PathBuf;

use eframe::egui::{Key, Modifiers};

use crate::command::{
    AppCommand, BulletChoice, FindQuery, GoToKind, GoToTarget, HeaderFooterPreset, HyperlinkSpec,
    MarginPreset, NumberingChoice, Orientation, PageNumberAlign, PageNumberPlacement,
    PageNumberPosition, PasteMode, PdfOptions, PrintSettings, ReplaceQuery, SaveFormat, ViewMode,
    ZoomCommand,
};
use aw_model::Justify;

/// One script step.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// Typed text (an `Event::Text`).
    Text(String),
    /// A key press and release.
    Key(Key, Modifiers),
    /// Mouse clicks (`count` presses) at a window position, `secondary` for right-click.
    Click {
        x: f32,
        y: f32,
        count: u8,
        secondary: bool,
    },
    /// Let frames pass.
    Wait(u32),
    /// Write the document (by extension).
    Save(PathBuf, SaveFormat),
    /// Export a PDF.
    ExportPdf(PathBuf),
    /// Open a file.
    Open(PathBuf),
    /// Print with default settings.
    Print,
    /// Dispatch a command through the shell.
    Command(AppCommand),
}

impl Step {
    /// Steps delivered as input events (in `raw_input_hook`).
    pub fn is_input(&self) -> bool {
        matches!(self, Step::Text(_) | Step::Key(..) | Step::Click { .. })
    }
}

/// Split typed text into text and key steps (`\n` = Enter, `\t` = Tab, `\\` = `\`).
pub fn typing_steps(text: &str) -> Vec<Step> {
    let mut out = Vec::new();
    let mut buf = String::new();
    let mut chars = text.chars().peekable();
    let flush = |buf: &mut String, out: &mut Vec<Step>| {
        if !buf.is_empty() {
            out.push(Step::Text(std::mem::take(buf)));
        }
    };
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('n') => {
                    flush(&mut buf, &mut out);
                    out.push(Step::Key(Key::Enter, Modifiers::NONE));
                }
                Some('t') => {
                    flush(&mut buf, &mut out);
                    out.push(Step::Key(Key::Tab, Modifiers::NONE));
                }
                Some('\\') => buf.push('\\'),
                Some(other) => {
                    buf.push('\\');
                    buf.push(other);
                }
                None => buf.push('\\'),
            },
            '\n' => {
                flush(&mut buf, &mut out);
                out.push(Step::Key(Key::Enter, Modifiers::NONE));
            }
            '\t' => {
                flush(&mut buf, &mut out);
                out.push(Step::Key(Key::Tab, Modifiers::NONE));
            }
            '\r' => {}
            c => buf.push(c),
        }
    }
    flush(&mut buf, &mut out);
    out
}

/// Parse a chord such as `ctrl+shift+Left` or `Enter`.
pub fn parse_chord(s: &str) -> Result<(Key, Modifiers), String> {
    let mut m = Modifiers::NONE;
    let parts: Vec<&str> = s
        .split('+')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    let Some((last, mods)) = parts.split_last() else {
        return Err(format!("empty key in '{s}'"));
    };
    for p in mods {
        match p.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => {
                m.ctrl = true;
                m.command = true;
            }
            "shift" => m.shift = true,
            "alt" => m.alt = true,
            other => return Err(format!("unknown modifier '{other}' in '{s}'")),
        }
    }
    let key = Key::from_name(last)
        .or_else(|| {
            let lower = last.to_ascii_lowercase();
            Some(match lower.as_str() {
                "left" => Key::ArrowLeft,
                "right" => Key::ArrowRight,
                "up" => Key::ArrowUp,
                "down" => Key::ArrowDown,
                "pgup" | "pageup" => Key::PageUp,
                "pgdn" | "pagedown" => Key::PageDown,
                "esc" => Key::Escape,
                "del" => Key::Delete,
                "ins" => Key::Insert,
                "return" => Key::Enter,
                "space" => Key::Space,
                _ => {
                    let mut c = last.chars();
                    match (c.next(), c.next()) {
                        (Some(ch), None) => Key::from_name(&ch.to_ascii_uppercase().to_string())?,
                        _ => return None,
                    }
                }
            })
        })
        .ok_or_else(|| format!("unknown key '{last}'"))?;
    Ok((key, m))
}

fn point(arg: &str) -> Result<(f32, f32), String> {
    let (x, y) = arg
        .split_once(',')
        .ok_or_else(|| format!("expected x,y, not '{arg}'"))?;
    let x: f32 = x.trim().parse().map_err(|_| format!("bad x in '{arg}'"))?;
    let y: f32 = y.trim().parse().map_err(|_| format!("bad y in '{arg}'"))?;
    if !(x.is_finite() && y.is_finite()) {
        return Err(format!("bad point '{arg}'"));
    }
    Ok((x, y))
}

fn style_id(name: &str) -> String {
    // Built-in names map to Word's English ids ("Heading 1" -> "Heading1"); the editor also
    // accepts names, so unknown ones pass through.
    let compact: String = name.chars().filter(|c| !c.is_whitespace()).collect();
    match compact.to_ascii_lowercase().as_str() {
        "normal" => "Normal".into(),
        "title" => "Title".into(),
        "subtitle" => "Subtitle".into(),
        "quote" => "Quote".into(),
        "nospacing" => "NoSpacing".into(),
        "listparagraph" => "ListParagraph".into(),
        s if s.starts_with("heading")
            && s[7..].parse::<u8>().is_ok_and(|n| (1..=9).contains(&n)) =>
        {
            format!("Heading{}", &s[7..])
        }
        _ => name.trim().to_owned(),
    }
}

/// Parse one `;`-separated step.
pub fn parse_step(raw: &str) -> Result<Vec<Step>, String> {
    use AppCommand as C;
    let s = raw.trim();
    if s.is_empty() {
        return Ok(Vec::new());
    }
    // Typed text is exact: `type: x ` types " x " (AutoCorrect and AutoFormat fire on the
    // space after a word, so scripts need leading and trailing spaces kept).
    if let Some((n, text)) = raw.trim_start().split_once(':')
        && matches!(n.trim().to_ascii_lowercase().as_str(), "type" | "text")
    {
        if text.is_empty() {
            return Err(format!("'{}' needs text", n.trim().to_ascii_lowercase()));
        }
        return Ok(typing_steps(text));
    }
    let (name, arg) = match s.split_once(':') {
        Some((n, a)) => (n.trim().to_ascii_lowercase(), Some(a.trim_start())),
        None => (s.to_ascii_lowercase(), None),
    };
    let need = |what: &str| {
        arg.filter(|a| !a.trim().is_empty())
            .ok_or_else(|| format!("'{name}' needs {what}"))
    };
    let cmd = |c: AppCommand| Ok(vec![Step::Command(c)]);
    let key = |k: Key| Ok(vec![Step::Key(k, Modifiers::NONE)]);
    match name.as_str() {
        "type" | "text" => Ok(typing_steps(need("text")?)),
        "key" => {
            let (k, m) = parse_chord(need("a key")?)?;
            Ok(vec![Step::Key(k, m)])
        }
        "enter" => key(Key::Enter),
        "tab" => key(Key::Tab),
        "backspace" => key(Key::Backspace),
        "delete" => key(Key::Delete),
        "left" => key(Key::ArrowLeft),
        "right" => key(Key::ArrowRight),
        "up" => key(Key::ArrowUp),
        "down" => key(Key::ArrowDown),
        "home" => key(Key::Home),
        "end" => key(Key::End),
        "escape" | "esc" => cmd(C::Escape),
        "click" | "dblclick" | "tripleclick" | "rclick" => {
            let (x, y) = point(need("x,y")?)?;
            let count = match name.as_str() {
                "dblclick" => 2,
                "tripleclick" => 3,
                _ => 1,
            };
            Ok(vec![Step::Click {
                x,
                y,
                count,
                secondary: name == "rclick",
            }])
        }
        "wait" => {
            let n: u32 = need("a frame count")?
                .trim()
                .parse()
                .map_err(|_| "wait needs a number of frames".to_owned())?;
            Ok(vec![Step::Wait(n.min(100_000))])
        }
        "save" | "save-as" | "saveas" => {
            let p = PathBuf::from(need("a path")?.trim());
            let format = SaveFormat::from_path(&p).unwrap_or(SaveFormat::Docx);
            if format == SaveFormat::Pdf {
                Ok(vec![Step::ExportPdf(p)])
            } else {
                Ok(vec![Step::Save(p, format)])
            }
        }
        "export-pdf" | "pdf" => Ok(vec![Step::ExportPdf(PathBuf::from(need("a path")?.trim()))]),
        "open" => Ok(vec![Step::Open(PathBuf::from(need("a path")?.trim()))]),
        "print" => Ok(vec![Step::Print]),
        "style" => cmd(C::ApplyStyle(style_id(need("a style name")?))),
        "font" => cmd(C::SetFont(need("a font name")?.trim().to_owned())),
        "size" => {
            let v: f32 = need("a size")?
                .trim()
                .parse()
                .map_err(|_| "size needs points".to_owned())?;
            cmd(C::SetFontSize(v))
        }
        "align" => cmd(C::Align(match need("left/center/right/justify")?.trim() {
            "left" => Justify::Left,
            "center" | "centre" => Justify::Center,
            "right" => Justify::Right,
            "justify" | "both" => Justify::Both,
            other => return Err(format!("unknown alignment '{other}'")),
        })),
        "zoom" => {
            let v: u16 = need("a percentage")?
                .trim()
                .trim_end_matches('%')
                .parse()
                .map_err(|_| "zoom needs a percentage".to_owned())?;
            cmd(C::Zoom(ZoomCommand::Percent(v)))
        }
        "table" => {
            let a = need("RxC")?;
            let (r, c) = a
                .split_once(['x', 'X'])
                .ok_or_else(|| "table needs RxC".to_owned())?;
            let rows: u16 = r.trim().parse().map_err(|_| "bad rows".to_owned())?;
            let cols: u16 = c.trim().parse().map_err(|_| "bad columns".to_owned())?;
            cmd(C::InsertTable { rows, cols })
        }
        "find" => cmd(C::SearchDocument(FindQuery {
            text: need("text")?.to_owned(),
            ..FindQuery::default()
        })),
        "replace" => {
            let a = need("a=>b")?;
            let (f, r) = a
                .split_once("=>")
                .ok_or_else(|| "replace needs find=>replacement".to_owned())?;
            cmd(C::ReplaceAll(ReplaceQuery {
                find: FindQuery {
                    text: f.to_owned(),
                    ..FindQuery::default()
                },
                replace_with: r.to_owned(),
            }))
        }
        "goto" => cmd(C::GoToTarget(GoToTarget {
            kind: GoToKind::Page,
            value: need("a page")?.trim().to_owned(),
        })),
        "picture" => cmd(C::InsertPictureFile(PathBuf::from(need("a path")?.trim()))),
        "link" => cmd(C::ApplyHyperlink(HyperlinkSpec {
            address: need("an address")?.trim().to_owned(),
            ..HyperlinkSpec::default()
        })),
        "bold" => cmd(C::Bold),
        "italic" => cmd(C::Italic),
        "underline" => cmd(C::Underline),
        "strikethrough" | "strike" => cmd(C::Strikethrough),
        "subscript" => cmd(C::Subscript),
        "superscript" => cmd(C::Superscript),
        "grow-font" => cmd(C::GrowFont),
        "shrink-font" => cmd(C::ShrinkFont),
        "clear-formatting" => cmd(C::ClearFormatting),
        "undo" => cmd(C::Undo),
        "redo" => cmd(C::Redo),
        "select-all" => cmd(C::SelectAll),
        "copy" => cmd(C::Copy),
        "cut" => cmd(C::Cut),
        "paste" => cmd(C::Paste {
            mode: PasteMode::KeepSource,
            text: None,
        }),
        "paste-text" => cmd(C::Paste {
            mode: PasteMode::TextOnly,
            text: None,
        }),
        "bullets" => cmd(C::Bullets(BulletChoice::Toggle)),
        "numbering" => cmd(C::Numbering(NumberingChoice::Toggle)),
        "indent" => cmd(C::IncreaseIndent),
        "outdent" => cmd(C::DecreaseIndent),
        "page-break" => cmd(C::InsertPageBreak),
        "line-break" => cmd(C::InsertLineBreak),
        "header" => cmd(C::InsertHeader(HeaderFooterPreset::Blank)),
        "footer" => cmd(C::InsertFooter(HeaderFooterPreset::Blank)),
        "close-header" | "close-footer" => cmd(C::CloseHeaderFooter),
        "page-number" => cmd(C::InsertPageNumber(PageNumberPlacement {
            position: PageNumberPosition::BottomOfPage,
            align: PageNumberAlign::Center,
            page_x_of_y: false,
        })),
        "show-marks" => cmd(C::ShowMarks),
        "ruler" => cmd(C::ToggleRuler),
        "nav-pane" | "navigation-pane" => cmd(C::ToggleNavigationPane),
        "landscape" => cmd(C::Orientation(Orientation::Landscape)),
        "portrait" => cmd(C::Orientation(Orientation::Portrait)),
        "margins-narrow" => cmd(C::Margins(MarginPreset::Narrow)),
        "margins-wide" => cmd(C::Margins(MarginPreset::Wide)),
        "find-next" => cmd(C::FindNext),
        "spelling" => cmd(C::Spelling),
        "print-layout" => cmd(C::SetView(ViewMode::PrintLayout)),
        "footnote" => cmd(C::InsertFootnote),
        "toc" => cmd(C::InsertTableOfContents(
            crate::command::TocStyle::Automatic1,
        )),
        "context-menu" => cmd(C::ContextMenu),
        "pdf-default" => Ok(vec![Step::Command(C::ExportPdfTo {
            path: PathBuf::from(need("a path")?),
            options: PdfOptions::default(),
        })]),
        other => Err(format!("unknown QA command '{other}'")),
    }
}

/// The whole script: typing first, then the commands.
pub fn parse_script(type_text: Option<&str>, commands: Option<&str>) -> Result<Vec<Step>, String> {
    let mut out = Vec::new();
    if let Some(t) = type_text {
        out.extend(typing_steps(t));
    }
    if let Some(c) = commands {
        for part in split_steps(c) {
            out.extend(parse_step(&part)?);
        }
    }
    Ok(out)
}

/// Split on `;` except `\;` (a literal semicolon inside a step).
fn split_steps(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek() == Some(&';') {
            cur.push(';');
            chars.next();
        } else if c == ';' {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    out.push(cur);
    out
}

/// Settings for `print` steps.
pub fn print_settings() -> PrintSettings {
    PrintSettings::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_turns_escapes_into_keys() {
        assert_eq!(
            typing_steps("Hi\\nthere\\tx\\\\y"),
            vec![
                Step::Text("Hi".into()),
                Step::Key(Key::Enter, Modifiers::NONE),
                Step::Text("there".into()),
                Step::Key(Key::Tab, Modifiers::NONE),
                Step::Text("x\\y".into()),
            ]
        );
        assert_eq!(typing_steps("a\nb").len(), 3);
        assert!(typing_steps("").is_empty());
    }

    #[test]
    fn commands_parse() {
        let s = parse_script(
            Some("Title"),
            Some("select-all; bold; style:Heading 1; key:ctrl+shift+Left; click:400,300; save:/tmp/x.docx; export-pdf:/tmp/x.pdf; replace:a=>b; table:2x3; wait:5"),
        )
        .unwrap();
        assert_eq!(s[0], Step::Text("Title".into()));
        assert_eq!(s[1], Step::Command(AppCommand::SelectAll));
        assert_eq!(s[2], Step::Command(AppCommand::Bold));
        assert_eq!(
            s[3],
            Step::Command(AppCommand::ApplyStyle("Heading1".into()))
        );
        let ctrl_shift = Modifiers {
            ctrl: true,
            command: true,
            shift: true,
            ..Modifiers::NONE
        };
        assert_eq!(s[4], Step::Key(Key::ArrowLeft, ctrl_shift));
        assert_eq!(
            s[5],
            Step::Click {
                x: 400.0,
                y: 300.0,
                count: 1,
                secondary: false
            }
        );
        assert_eq!(s[6], Step::Save("/tmp/x.docx".into(), SaveFormat::Docx));
        assert_eq!(s[7], Step::ExportPdf("/tmp/x.pdf".into()));
        assert!(
            matches!(&s[8], Step::Command(AppCommand::ReplaceAll(q)) if q.find.text == "a" && q.replace_with == "b")
        );
        assert_eq!(
            s[9],
            Step::Command(AppCommand::InsertTable { rows: 2, cols: 3 })
        );
        assert_eq!(s[10], Step::Wait(5));
        assert!(s[0].is_input() && !s[1].is_input());
    }

    #[test]
    fn bad_commands_are_errors() {
        assert!(parse_script(None, Some("frobnicate")).is_err());
        assert!(parse_script(None, Some("size:big")).is_err());
        assert!(parse_script(None, Some("click:1")).is_err());
        assert!(parse_script(None, Some("key:hyper+x")).is_err());
        assert!(parse_script(None, Some("save:")).is_err());
        assert!(parse_script(None, Some("align:diagonal")).is_err());
        assert_eq!(parse_script(None, Some(" ; ;")).unwrap(), vec![]);
        // `\;` is a literal semicolon.
        assert_eq!(
            parse_script(None, Some("type:a\\;b")).unwrap(),
            vec![Step::Text("a;b".into())]
        );
        // QA: "type:teh ;" lost the space that fires AutoCorrect, and "type: end" the
        // space in front; typed text is kept exactly.
        assert_eq!(
            parse_script(None, Some("type:teh ; text: end ;bold")).unwrap(),
            vec![
                Step::Text("teh ".into()),
                Step::Text(" end ".into()),
                Step::Command(AppCommand::Bold)
            ]
        );
        assert!(parse_script(None, Some("type:")).is_err());
        assert_eq!(
            parse_script(None, Some(" TYPE:x")).unwrap(),
            vec![Step::Text("x".into())]
        );
        assert_eq!(parse_chord("Enter").unwrap().0, Key::Enter);
        assert_eq!(parse_chord("ctrl+b").unwrap().0, Key::B);
        assert_eq!(style_id("heading 3"), "Heading3");
        assert_eq!(style_id("My Style"), "My Style");
    }
}
