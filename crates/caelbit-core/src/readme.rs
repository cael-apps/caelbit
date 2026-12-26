//! Readmes: how a table or one of its extensions is used, written by its author in Markdown.
//!
//! A table names its readme in its table file (`readme = "my-table.md"`), and so does each of its
//! extensions, in its `[[extension]]` block. CaelBit shows a readme in a window of its own.
//!
//! A readme comes with a table, and a table can come from anyone. So the text is never turned
//! into HTML. It is read here into a short list of known pieces ([`Block`] and [`Span`]), and the
//! window draws those pieces and nothing else. What isn't one of them is shown as the plain text
//! it is: a picture, a table, HTML. Nothing in a readme is ever loaded, opened or run.
//!
//! The reader holds for any text at all, also one written to do harm: how deep things can be
//! inside each other and how many pieces there can be are both limited, and the address of a link
//! keeps only the signs that can be seen.

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use serde::Serialize;

/// The biggest readme CaelBit shows, in bytes of text.
pub const MAX_BYTES: usize = 512 * 1024;
/// How deep quotes and lists can be inside each other. What is deeper is shown at this depth.
pub const MAX_DEPTH: usize = 24;
/// The most pieces a readme is read into. What comes after is left out, and the last piece says so.
pub const MAX_PIECES: usize = 50_000;

/// What the last piece says when a readme has more pieces than [`MAX_PIECES`].
pub const CUT_SHORT: &str = "The rest of this readme is not shown: it is too long.";

/// A piece that stands by itself, one under the other.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Block {
    /// A heading. `level` is 1 for the biggest, down to 6.
    Heading { level: u8, spans: Vec<Span> },
    /// A paragraph.
    Para { spans: Vec<Span> },
    /// A block of code, or of anything else that keeps its spaces and line ends.
    Code { text: String },
    /// A list. `ordered`: numbered, counting up from `start`. Each item is what it holds.
    List {
        ordered: bool,
        start: u64,
        items: Vec<Vec<Block>>,
    },
    /// A quote: what it holds, set apart.
    Quote { blocks: Vec<Block> },
    /// A line across.
    Rule,
}

/// A piece of a line of text.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Span {
    Text {
        text: String,
    },
    /// Bold.
    Strong {
        spans: Vec<Span>,
    },
    /// Italic.
    Em {
        spans: Vec<Span>,
    },
    /// Code inside a line.
    Code {
        text: String,
    },
    /// A link: its text, and the address it names. CaelBit shows both and opens nothing.
    Link {
        spans: Vec<Span>,
        address: String,
    },
    /// The line ends here.
    Break,
}

/// How deep bold, italic and links can be inside each other. What is deeper keeps its text and
/// loses its own look.
const MAX_INLINE: usize = 8;

/// A sign that can be seen in an address, or a plain space. What is left out: line ends, tabs
/// and the other signs that only steer (controls), and the marks that can't be seen but change how
/// the text after them is shown or joined (the ones that turn text around, zero-width ones, the
/// soft hyphen, the mark some files start with).
fn seen_in_an_address(c: char) -> bool {
    !(c.is_control()
        || matches!(c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e007f}'))
}

/// Something that is open while the text is read, with what it holds so far.
enum Frame {
    /// The readme itself. Always there, at the bottom.
    Root(Vec<Block>),
    Quote(Vec<Block>),
    Item(Vec<Block>),
    List {
        ordered: bool,
        start: u64,
        items: Vec<Vec<Block>>,
    },
    /// `implied`: a line of text that stands in a list item (or the like) without a paragraph of
    /// its own. It ends where the next block starts or the thing it stands in ends.
    Para {
        spans: Vec<Span>,
        implied: bool,
    },
    Heading {
        level: u8,
        spans: Vec<Span>,
    },
    Em(Vec<Span>),
    Strong(Vec<Span>),
    Link {
        spans: Vec<Span>,
        address: String,
    },
    Code(String),
    Html(String),
}

struct Reader {
    /// What is open, the innermost last.
    open: Vec<Frame>,
    /// For each thing the Markdown has started and not ended: how many frames were open before it,
    /// when it got a frame of its own, or `None` when it didn't (too deep, or not one of the pieces):
    /// what is inside such a thing goes to whatever is open around it.
    marks: Vec<Option<usize>>,
    /// How many pieces were made so far.
    pieces: usize,
}

impl Reader {
    fn is_container(frame: Option<&Frame>) -> bool {
        matches!(
            frame,
            Some(Frame::Root(_) | Frame::Quote(_) | Frame::Item(_))
        )
    }

    /// How many quotes and lists are open inside each other.
    fn nested(&self) -> usize {
        self.open
            .iter()
            .filter(|f| matches!(f, Frame::Quote(_) | Frame::List { .. }))
            .count()
    }

    /// How many of bold, italic and link are open inside each other.
    fn inline_nested(&self) -> usize {
        self.open
            .iter()
            .filter(|f| matches!(f, Frame::Em(_) | Frame::Strong(_) | Frame::Link { .. }))
            .count()
    }

    /// Put a finished block into whatever holds blocks here.
    fn put_block(&mut self, block: Block) {
        // (a line of text that is still open ends where a block starts)
        while self.open.len() > 1
            && !Self::is_container(self.open.last())
            && !matches!(self.open.last(), Some(Frame::List { .. }))
        {
            self.close();
        }
        match self.open.last_mut() {
            Some(Frame::Root(blocks) | Frame::Quote(blocks) | Frame::Item(blocks)) => {
                blocks.push(block)
            }
            Some(Frame::List { items, .. }) => items.push(vec![block]),
            _ => {}
        }
    }

    /// Make sure a line of text is open: a paragraph is started where there is none.
    fn line(&mut self) {
        if matches!(self.open.last(), Some(Frame::List { .. })) {
            self.open.push(Frame::Item(Vec::new()));
        }
        if Self::is_container(self.open.last()) {
            self.pieces += 1;
            self.open.push(Frame::Para {
                spans: Vec::new(),
                implied: true,
            });
        }
    }

    /// Put a piece of a line into the line that is open. Text that follows text becomes one piece.
    fn put_span(&mut self, span: Span) {
        if let Some(Frame::Code(text) | Frame::Html(text)) = self.open.last_mut() {
            if let Span::Text { text: more } | Span::Code { text: more } = &span {
                text.push_str(more);
            }
            return;
        }
        self.line();
        let Some(
            Frame::Para { spans, .. }
            | Frame::Heading { spans, .. }
            | Frame::Em(spans)
            | Frame::Strong(spans)
            | Frame::Link { spans, .. },
        ) = self.open.last_mut()
        else {
            return;
        };
        match (spans.last_mut(), span) {
            (Some(Span::Text { text }), Span::Text { text: more }) => text.push_str(&more),
            (_, span) => {
                self.pieces += 1;
                spans.push(span);
            }
        }
    }

    fn text(&mut self, text: &str) {
        if !text.is_empty() {
            self.put_span(Span::Text {
                text: text.to_string(),
            });
        }
    }

    /// End a line of text that had no paragraph of its own, if one is open.
    fn close_implied(&mut self) {
        if matches!(self.open.last(), Some(Frame::Para { implied: true, .. })) {
            self.close();
        }
    }

    /// End the innermost thing that is open, and put it into what is around it.
    fn close(&mut self) {
        if self.open.len() <= 1 {
            return; // (the readme itself stays open until the end)
        }
        match self.open.pop() {
            Some(Frame::Quote(blocks)) if !blocks.is_empty() => {
                self.put_block(Block::Quote { blocks })
            }
            Some(Frame::Item(blocks)) => match self.open.last_mut() {
                Some(Frame::List { items, .. }) => items.push(blocks),
                _ => blocks.into_iter().for_each(|b| self.put_block(b)),
            },
            Some(Frame::List {
                ordered,
                start,
                items,
            }) if !items.is_empty() => self.put_block(Block::List {
                ordered,
                start,
                items,
            }),
            Some(Frame::Para { spans, .. }) if !spans.is_empty() => {
                self.put_block(Block::Para { spans })
            }
            Some(Frame::Heading { level, spans }) if !spans.is_empty() => {
                self.put_block(Block::Heading { level, spans })
            }
            Some(Frame::Em(spans)) if !spans.is_empty() => self.put_inner(Span::Em { spans }),
            Some(Frame::Strong(spans)) if !spans.is_empty() => {
                self.put_inner(Span::Strong { spans })
            }
            Some(Frame::Link { spans, address }) if !spans.is_empty() || !address.is_empty() => {
                self.put_inner(Span::Link { spans, address })
            }
            // code keeps its lines; the line end after the last one is not part of it
            Some(Frame::Code(text)) => self.put_block(Block::Code {
                text: text.strip_suffix('\n').unwrap_or(&text).to_string(),
            }),
            Some(Frame::Html(text)) if !text.trim().is_empty() => self.put_block(Block::Para {
                spans: vec![Span::Text {
                    text: text.trim_end().to_string(),
                }],
            }),
            _ => {}
        }
    }

    /// Put a finished bold, italic or link into the line around it. (It was counted when it was
    /// started, and it is never joined to text next to it.)
    fn put_inner(&mut self, span: Span) {
        self.line();
        if let Some(
            Frame::Para { spans, .. }
            | Frame::Heading { spans, .. }
            | Frame::Em(spans)
            | Frame::Strong(spans)
            | Frame::Link { spans, .. },
        ) = self.open.last_mut()
        {
            spans.push(span);
        }
    }

    fn start(&mut self, tag: Tag) {
        let inline = matches!(
            tag,
            Tag::Emphasis
                | Tag::Strong
                | Tag::Link { .. }
                | Tag::Strikethrough
                | Tag::Superscript
                | Tag::Subscript
        );
        if inline {
            self.line();
        } else {
            self.close_implied();
        }
        let frame = match tag {
            Tag::Paragraph => Some(Frame::Para {
                spans: Vec::new(),
                implied: false,
            }),
            Tag::Heading { level, .. } => Some(Frame::Heading {
                level: level as u8,
                spans: Vec::new(),
            }),
            Tag::BlockQuote(_) if self.nested() < MAX_DEPTH => Some(Frame::Quote(Vec::new())),
            Tag::List(first) if self.nested() < MAX_DEPTH => Some(Frame::List {
                ordered: first.is_some(),
                start: first.unwrap_or(1),
                items: Vec::new(),
            }),
            // (an item has a frame of its own exactly when its list has one)
            Tag::Item if matches!(self.open.last(), Some(Frame::List { .. })) => {
                Some(Frame::Item(Vec::new()))
            }
            Tag::CodeBlock(_) => Some(Frame::Code(String::new())),
            Tag::HtmlBlock => Some(Frame::Html(String::new())),
            Tag::Emphasis if self.inline_nested() < MAX_INLINE => Some(Frame::Em(Vec::new())),
            Tag::Strong if self.inline_nested() < MAX_INLINE => Some(Frame::Strong(Vec::new())),
            // (the address is shown and can be copied: it keeps only what can be seen of it)
            Tag::Link { dest_url, .. } if self.inline_nested() < MAX_INLINE => Some(Frame::Link {
                spans: Vec::new(),
                address: dest_url
                    .chars()
                    .filter(|c| seen_in_an_address(*c))
                    .collect(),
            }),
            _ => None,
        };
        match frame {
            Some(frame) => {
                self.marks.push(Some(self.open.len()));
                // (a list's item is a piece too: the window draws one thing for each. HTML
                // becomes two, a paragraph and its text)
                self.pieces += if matches!(frame, Frame::Html(_)) {
                    2
                } else {
                    1
                };
                self.open.push(frame);
            }
            None => self.marks.push(None),
        }
    }

    fn end(&mut self, tag: TagEnd) {
        let inline = matches!(
            tag,
            TagEnd::Emphasis
                | TagEnd::Strong
                | TagEnd::Link
                | TagEnd::Image
                | TagEnd::Strikethrough
                | TagEnd::Superscript
                | TagEnd::Subscript
        );
        match self.marks.pop() {
            // everything that was opened since it started ends with it
            Some(Some(height)) => {
                while self.open.len() > height.max(1) {
                    self.close();
                }
            }
            // something that had no frame of its own: a line of text standing in it ends with it,
            // so that the next thing's text starts a paragraph of its own
            _ if !inline => self.close_implied(),
            _ => {}
        }
    }
}

/// Read Markdown into pieces. Any text gives pieces: there is no Markdown that is an error.
///
/// What CaelBit doesn't draw comes out as text: a picture as it is written in the file, HTML as it
/// is written, a table as its rows as they are written, in a block that keeps their spaces. A
/// line end inside a paragraph is a space. Quotes
/// and lists deeper than [`MAX_DEPTH`] are shown at that depth, and a readme of more than
/// [`MAX_PIECES`] pieces is cut there, with a last paragraph that says so ([`CUT_SHORT`]).
pub fn parse(markdown: &str) -> Vec<Block> {
    let mut r = Reader {
        open: vec![Frame::Root(Vec::new())],
        marks: Vec::new(),
        pieces: 0,
    };
    // (Plain Markdown. Of the crate's extras only tables are switched on, and only to know
    // where one is: a table is not drawn, its rows are shown as the text they were written as.)
    let mut events = Parser::new_ext(markdown, Options::ENABLE_TABLES).into_offset_iter();
    let mut cut = false;
    while let Some((event, range)) = events.next() {
        match event {
            Event::Start(Tag::Table(_)) => {
                // (nothing in a table's cells is read as Markdown: all of it is passed over)
                for (e, _) in events.by_ref() {
                    if matches!(e, Event::End(TagEnd::Table)) {
                        break;
                    }
                }
                r.close_implied();
                r.pieces += 1;
                r.put_block(Block::Code {
                    text: markdown.get(range).unwrap_or("").trim_end().to_string(),
                });
            }
            Event::Start(Tag::Image { .. }) => {
                // A picture stays the text it was written as: nothing is ever loaded. Whatever
                // the Markdown has inside it is passed over.
                let mut inside = 1;
                for (e, _) in events.by_ref() {
                    match e {
                        Event::Start(Tag::Image { .. }) => inside += 1,
                        Event::End(TagEnd::Image) => inside -= 1,
                        _ => {}
                    }
                    if inside == 0 {
                        break;
                    }
                }
                r.text(markdown.get(range).unwrap_or(""));
            }
            Event::Start(tag) => r.start(tag),
            Event::End(tag) => r.end(tag),
            Event::Text(text)
            | Event::Html(text)
            | Event::InlineHtml(text)
            | Event::InlineMath(text)
            | Event::DisplayMath(text)
            | Event::FootnoteReference(text) => r.text(&text),
            Event::Code(text) => r.put_span(Span::Code {
                text: text.into_string(),
            }),
            Event::SoftBreak => r.text(" "),
            Event::HardBreak => r.put_span(Span::Break),
            Event::Rule => {
                r.close_implied();
                r.pieces += 1;
                r.put_block(Block::Rule);
            }
            Event::TaskListMarker(_) => {}
        }
        if r.pieces > MAX_PIECES {
            cut = true;
            break;
        }
    }
    while r.open.len() > 1 {
        r.close();
    }
    let Some(Frame::Root(mut blocks)) = r.open.pop() else {
        return Vec::new();
    };
    if cut {
        blocks.push(Block::Para {
            spans: vec![Span::Text {
                text: CUT_SHORT.to_string(),
            }],
        });
    }
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(t: &str) -> Span {
        Span::Text { text: t.into() }
    }
    fn para(spans: Vec<Span>) -> Block {
        Block::Para { spans }
    }
    fn words(t: &str) -> Block {
        para(vec![text(t)])
    }
    fn code(t: &str) -> Span {
        Span::Code { text: t.into() }
    }

    /// How deep quotes and lists are inside each other, at the deepest place.
    fn depth(blocks: &[Block]) -> usize {
        blocks
            .iter()
            .map(|b| match b {
                Block::Quote { blocks } => 1 + depth(blocks),
                Block::List { items, .. } => 1 + items.iter().map(|i| depth(i)).max().unwrap_or(0),
                _ => 0,
            })
            .max()
            .unwrap_or(0)
    }

    /// How many pieces there are: blocks, a list's items, and spans, all together.
    fn pieces(blocks: &[Block]) -> usize {
        fn spans(s: &[Span]) -> usize {
            s.iter()
                .map(|s| match s {
                    Span::Strong { spans: inner }
                    | Span::Em { spans: inner }
                    | Span::Link { spans: inner, .. } => 1 + spans(inner),
                    _ => 1,
                })
                .sum()
        }
        blocks
            .iter()
            .map(|b| match b {
                Block::Heading { spans: s, .. } | Block::Para { spans: s } => 1 + spans(s),
                Block::List { items, .. } => 1 + items.iter().map(|i| 1 + pieces(i)).sum::<usize>(),
                Block::Quote { blocks } => 1 + pieces(blocks),
                Block::Code { .. } | Block::Rule => 1,
            })
            .sum()
    }

    /// Every bit of text in the pieces, in order, with a space between pieces.
    fn all_text(blocks: &[Block]) -> String {
        fn spans(s: &[Span], out: &mut Vec<String>) {
            for s in s {
                match s {
                    Span::Text { text } | Span::Code { text } => out.push(text.clone()),
                    Span::Strong { spans: inner } | Span::Em { spans: inner } => spans(inner, out),
                    Span::Link {
                        spans: inner,
                        address,
                    } => {
                        spans(inner, out);
                        out.push(address.clone());
                    }
                    Span::Break => {}
                }
            }
        }
        fn walk(blocks: &[Block], out: &mut Vec<String>) {
            for b in blocks {
                match b {
                    Block::Heading { spans: s, .. } | Block::Para { spans: s } => spans(s, out),
                    Block::Code { text } => out.push(text.clone()),
                    Block::List { items, .. } => items.iter().for_each(|i| walk(i, out)),
                    Block::Quote { blocks } => walk(blocks, out),
                    Block::Rule => {}
                }
            }
        }
        let mut out = Vec::new();
        walk(blocks, &mut out);
        out.join(" ")
    }

    #[test]
    fn headings_and_paragraphs_with_bold_italic_and_code() {
        let got = parse("# Healing\n\nA *button* that **heals** the party, and `Damage taken`.\n\n### Before you use it\n\nLoad a save.\n");
        assert_eq!(
            got,
            vec![
                Block::Heading {
                    level: 1,
                    spans: vec![text("Healing")]
                },
                para(vec![
                    text("A "),
                    Span::Em {
                        spans: vec![text("button")]
                    },
                    text(" that "),
                    Span::Strong {
                        spans: vec![text("heals")]
                    },
                    text(" the party, and "),
                    code("Damage taken"),
                    text(".")
                ]),
                Block::Heading {
                    level: 3,
                    spans: vec![text("Before you use it")]
                },
                words("Load a save."),
            ]
        );
        // bold inside italic, and a heading written with a line under it
        let got = parse("Title\n=====\n\n*a **b** c*\n");
        assert_eq!(
            got,
            vec![
                Block::Heading {
                    level: 1,
                    spans: vec![text("Title")]
                },
                para(vec![Span::Em {
                    spans: vec![
                        text("a "),
                        Span::Strong {
                            spans: vec![text("b")]
                        },
                        text(" c")
                    ]
                }])
            ]
        );
    }

    #[test]
    fn nothing_gives_nothing() {
        assert_eq!(parse(""), vec![]);
        assert_eq!(parse("   \n\n\t\n"), vec![]);
    }

    #[test]
    fn a_line_end_inside_a_paragraph_is_a_space_and_a_forced_one_is_a_break() {
        // text wrapped in the file is one paragraph, with spaces where the lines ended
        assert_eq!(parse("one\ntwo\nthree\n"), vec![words("one two three")]);
        // two spaces at the end of a line, or a backslash, end the line for good
        assert_eq!(
            parse("one  \ntwo\\\nthree\n"),
            vec![para(vec![
                text("one"),
                Span::Break,
                text("two"),
                Span::Break,
                text("three")
            ])]
        );
        // signs with a backslash before them, and named signs, are part of the text around them
        assert_eq!(
            parse("a \\* b &amp; c &copy;\n"),
            vec![words("a * b & c ©")]
        );
    }

    #[test]
    fn lists_with_bullets_and_with_numbers() {
        let got = parse("- Load a save.\n- Turn **Wrath** on.\n");
        assert_eq!(
            got,
            vec![Block::List {
                ordered: false,
                start: 1,
                items: vec![
                    vec![words("Load a save.")],
                    vec![para(vec![
                        text("Turn "),
                        Span::Strong {
                            spans: vec![text("Wrath")]
                        },
                        text(" on.")
                    ])]
                ]
            }]
        );
        // a numbered list counts from the number it starts with
        let got = parse("3. three\n4. four\n");
        assert_eq!(
            got,
            vec![Block::List {
                ordered: true,
                start: 3,
                items: vec![vec![words("three")], vec![words("four")]]
            }]
        );
        // items with room between them, and an item of two paragraphs
        let got = parse("1. one\n\n   more of one\n\n2. two\n");
        assert_eq!(
            got,
            vec![Block::List {
                ordered: true,
                start: 1,
                items: vec![vec![words("one"), words("more of one")], vec![words("two")]]
            }]
        );
    }

    #[test]
    fn a_list_inside_a_list_belongs_to_its_item() {
        let got = parse("- outer\n  - inner one\n  - inner two\n- next\n");
        assert_eq!(
            got,
            vec![Block::List {
                ordered: false,
                start: 1,
                items: vec![
                    vec![
                        words("outer"),
                        Block::List {
                            ordered: false,
                            start: 1,
                            items: vec![vec![words("inner one")], vec![words("inner two")]]
                        }
                    ],
                    vec![words("next")]
                ],
            }]
        );
    }

    #[test]
    fn code_blocks_keep_their_lines_and_spaces() {
        let got = parse("Before.\n\n```toml\nreadme = \"my-table.md\"\n\n  [[extension]]\n```\n\n    four spaces in\n    is code too\n");
        assert_eq!(
            got,
            vec![
                words("Before."),
                Block::Code {
                    text: "readme = \"my-table.md\"\n\n  [[extension]]".into()
                },
                Block::Code {
                    text: "four spaces in\nis code too".into()
                }
            ]
        );
        // Markdown inside code is not read as Markdown
        assert_eq!(
            parse("```\n*not italic* <b>not HTML</b> [not](a-link)\n```\n"),
            vec![Block::Code {
                text: "*not italic* <b>not HTML</b> [not](a-link)".into()
            }]
        );
        assert_eq!(
            parse("Use `*stars*` here.\n"),
            vec![para(vec![text("Use "), code("*stars*"), text(" here.")])]
        );
    }

    #[test]
    fn quotes_and_lines_across() {
        let got = parse("> Save the game first.\n>\n> - really\n\n---\n\nAfter.\n");
        assert_eq!(
            got,
            vec![
                Block::Quote {
                    blocks: vec![
                        words("Save the game first."),
                        Block::List {
                            ordered: false,
                            start: 1,
                            items: vec![vec![words("really")]]
                        }
                    ]
                },
                Block::Rule,
                words("After.")
            ]
        );
    }

    #[test]
    fn a_link_keeps_its_text_and_its_address() {
        let link = |t: &str, a: &str| Span::Link {
            spans: vec![text(t)],
            address: a.into(),
        };
        assert_eq!(
            parse("See [the wiki](https://example.com/wiki?a=1&b=2).\n"),
            vec![para(vec![
                text("See "),
                link("the wiki", "https://example.com/wiki?a=1&b=2"),
                text(".")
            ])]
        );
        // an address written by itself between < and >
        assert_eq!(
            parse("<https://example.com/x>\n"),
            vec![para(vec![link(
                "https://example.com/x",
                "https://example.com/x"
            )])]
        );
        // a link whose address is written further down
        assert_eq!(
            parse("See [the wiki][w].\n\n[w]: https://example.com/w\n"),
            vec![para(vec![
                text("See "),
                link("the wiki", "https://example.com/w"),
                text(".")
            ])]
        );
        // formatting inside a link's text; any address is kept as text, whatever it says
        let got = parse("[**bold** text](javascript:alert(1))\n");
        assert_eq!(
            got,
            vec![para(vec![Span::Link {
                spans: vec![
                    Span::Strong {
                        spans: vec![text("bold")]
                    },
                    text(" text")
                ],
                address: "javascript:alert(1)".into()
            }])]
        );
    }

    #[test]
    fn a_picture_is_shown_as_the_text_it_is_written_as() {
        // nothing is ever loaded: a picture stays the text its author typed
        assert_eq!(
            parse("Look: ![the map](https://example.com/map.png \"A map\") here.\n"),
            vec![words(
                "Look: ![the map](https://example.com/map.png \"A map\") here."
            )]
        );
        // also a picture inside a link, and one with formatting in its text
        let got = parse("[![badge *one*](https://example.com/b.svg)](https://example.com)\n");
        assert_eq!(
            got,
            vec![para(vec![Span::Link {
                spans: vec![text("![badge *one*](https://example.com/b.svg)")],
                address: "https://example.com".into()
            }])]
        );
    }

    #[test]
    fn html_is_shown_as_the_text_it_is() {
        // a block of HTML
        assert_eq!(
            parse("<script>alert(1)</script>\n\nAfter.\n"),
            vec![words("<script>alert(1)</script>"), words("After.")]
        );
        let got =
            parse("<div onclick=\"x()\">\n  <img src=\"https://example.com/p.png\">\n</div>\n");
        assert_eq!(
            got,
            vec![words(
                "<div onclick=\"x()\">\n  <img src=\"https://example.com/p.png\">\n</div>"
            )]
        );
        // HTML inside a line
        assert_eq!(
            parse("a <b>bold</b> <img src=x onerror=y> c\n"),
            vec![words("a <b>bold</b> <img src=x onerror=y> c")]
        );
        assert_eq!(
            parse("<!-- a comment -->\n"),
            vec![words("<!-- a comment -->")]
        );
    }

    #[test]
    fn a_table_is_shown_as_the_text_it_is_written_as() {
        // A table is not one of the pieces. Its rows are shown as they were typed, one under the
        // other, in a block that keeps their spaces (so the columns stay under each other).
        let got = parse("Keys:\n\n| Key | Does |\n|-----|------|\n| F5  | Heal |\n\nAfter.\n");
        assert_eq!(
            got,
            vec![
                words("Keys:"),
                Block::Code {
                    text: "| Key | Does |\n|-----|------|\n| F5  | Heal |".into()
                },
                words("After.")
            ]
        );
        // what is in its cells is not read as Markdown either
        let got = parse("| *a* | [b](https://example.com) | ![c](https://example.com/c.png) |\n|---|---|---|\n| <b>d</b> | `e` | f |\n");
        assert_eq!(got, vec![Block::Code { text: "| *a* | [b](https://example.com) | ![c](https://example.com/c.png) |\n|---|---|---|\n| <b>d</b> | `e` | f |".into() }]);
        // rows without the line of dashes under the first are no table: they are a paragraph
        assert_eq!(
            parse("| a | b |\n| c | d |\n"),
            vec![words("| a | b | | c | d |")]
        );
    }

    #[test]
    fn an_address_is_only_what_can_be_seen_of_it() {
        // An address is shown, and copied when asked. Signs that can't be seen, or that change how
        // what follows is shown (a line end, a tab, the marks that turn text around), are left out
        // of it, so what gets copied is what was read.
        let address = |markdown: &str| match parse(markdown).first() {
            Some(Block::Para { spans }) => match spans.first() {
                Some(Span::Link { address, .. }) => address.clone(),
                other => panic!("{other:?}"),
            },
            other => panic!("{other:?}"),
        };
        assert_eq!(address("[x](<https://example.com/a&#10;b&#13;c&#9;d&#x202E;e&#x200B;f&#x2066;g&#xFEFF;h&#x200F;i&#xAD;j&#x7F;k>)\n"), "https://example.com/abcdefghijk");
        assert_eq!(address("[x](<cmd&#10;evil>)\n"), "cmdevil");
        // a space and every sign that can be seen stay as they are
        assert_eq!(
            address("[x](<https://example.com/a b?q=ü&r=%20#é>)\n"),
            "https://example.com/a b?q=ü&r=%20#é"
        );
        // the text of a link is text like any other: nothing is taken out of it
        assert_eq!(
            parse("[a&#x202E;b](https://example.com)\n"),
            vec![para(vec![Span::Link {
                spans: vec![text("a\u{202e}b")],
                address: "https://example.com".into()
            }])]
        );
    }

    #[test]
    fn a_list_of_a_quarter_million_empty_items_is_cut_short() {
        // (an item is a piece too: the window draws one thing for each)
        let got = parse(&"-\n".repeat(MAX_BYTES / 2));
        assert!(pieces(&got) <= MAX_PIECES + 4, "{}", pieces(&got));
        assert_eq!(got.last(), Some(&words(CUT_SHORT)));
        let Some(Block::List { items, .. }) = got.first() else {
            panic!("{:?}", got.first())
        };
        assert!(
            items.len() <= MAX_PIECES && items.len() >= MAX_PIECES / 2,
            "{}",
            items.len()
        );
        // items with something in them
        let got = parse(&"1. x\n".repeat(MAX_BYTES / 5));
        assert!(pieces(&got) <= MAX_PIECES + 4, "{}", pieces(&got));
        assert_eq!(got.last(), Some(&words(CUT_SHORT)));
    }

    #[test]
    fn the_pieces_go_to_the_window_as_plain_data() {
        let got = serde_json::to_value(parse("## Use\n\nA [link](https://example.com) and `code`  \nnext\n\n1. one\n\n---\n\n> quote\n\n```\ncode\n```\n")).unwrap();
        assert_eq!(
            got,
            serde_json::json!([
                { "kind": "heading", "level": 2, "spans": [{ "kind": "text", "text": "Use" }] },
                { "kind": "para", "spans": [
                    { "kind": "text", "text": "A " },
                    { "kind": "link", "spans": [{ "kind": "text", "text": "link" }], "address": "https://example.com" },
                    { "kind": "text", "text": " and " },
                    { "kind": "code", "text": "code" },
                    { "kind": "break" },
                    { "kind": "text", "text": "next" },
                ] },
                { "kind": "list", "ordered": true, "start": 1, "items": [[{ "kind": "para", "spans": [{ "kind": "text", "text": "one" }] }]] },
                { "kind": "rule" },
                { "kind": "quote", "blocks": [{ "kind": "para", "spans": [{ "kind": "text", "text": "quote" }] }] },
                { "kind": "code", "text": "code" },
            ])
        );
        let got = serde_json::to_value(parse("*a* **b**\n")).unwrap();
        assert_eq!(
            got[0]["spans"][0],
            serde_json::json!({ "kind": "em", "spans": [{ "kind": "text", "text": "a" }] })
        );
        assert_eq!(
            got[0]["spans"][2],
            serde_json::json!({ "kind": "strong", "spans": [{ "kind": "text", "text": "b" }] })
        );
    }

    /// The interface test runs the window against a fake back end, which can't read Markdown. It
    /// answers with pieces that were read here from sample readmes, kept next to it in
    /// `app/ui-test/readme-samples.json`. This test fails when those pieces are no longer what the
    /// reader gives, so the window is never tested against pieces the real back end wouldn't send.
    /// To write them again after a change: run this test with `CAELBIT_WRITE_README_SAMPLES=1`.
    #[test]
    fn the_samples_the_interface_test_shows_are_what_the_reader_gives() {
        let path = std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../app/ui-test/readme-samples.json"
        ));
        let mut samples: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let write = std::env::var_os("CAELBIT_WRITE_README_SAMPLES").is_some();
        let list = samples.as_array_mut().unwrap();
        assert!(list.len() >= 2, "a table's readme and an extension's");
        for sample in list.iter_mut() {
            let md = sample["md"]
                .as_str()
                .expect("the sample's Markdown")
                .to_string();
            let now = serde_json::to_value(parse(&md)).unwrap();
            if write {
                sample["blocks"] = now;
            } else {
                assert_eq!(
                    sample["blocks"], now,
                    "{}: the pieces in readme-samples.json are not what the reader gives now",
                    sample["file"]
                );
            }
        }
        if write {
            std::fs::write(path, serde_json::to_string_pretty(&samples).unwrap() + "\n").unwrap();
        }
    }

    // ---- a readme written to hurt. CaelBit must neither crash nor hang, whatever the text.

    #[test]
    fn quotes_thousands_deep_are_shown_at_the_deepest_depth_there_is() {
        let got = parse(&format!("{}deep down\n", "> ".repeat(5000)));
        assert!(depth(&got) <= MAX_DEPTH, "{}", depth(&got));
        assert!(
            depth(&got) >= MAX_DEPTH - 2,
            "quotes up to the limit are still quotes: {}",
            depth(&got)
        );
        assert!(
            all_text(&got).contains("deep down"),
            "the text is still there"
        );
        // what the window gets can be written out (deep nesting would overflow a writer's stack)
        assert!(serde_json::to_string(&got).unwrap().contains("deep down"));
    }

    #[test]
    fn lists_hundreds_deep_are_shown_at_the_deepest_depth_there_is() {
        let text: String = (0..300)
            .map(|i| format!("{}- item {i}\n", "  ".repeat(i)))
            .collect();
        let got = parse(&text);
        assert!(depth(&got) <= MAX_DEPTH, "{}", depth(&got));
        let all = all_text(&got);
        for i in [0, 1, 22, 23, 24, 25, 150, 299] {
            assert!(
                all.contains(&format!("item {i}")),
                "item {i} is still there"
            );
        }
        // an item past the limit is a paragraph of its own, not glued to the items around it
        let json = serde_json::to_string(&got).unwrap();
        assert!(
            json.contains(r#"{"kind":"para","spans":[{"kind":"text","text":"item 150"}]}"#),
            "{}",
            &json[json.len() - 300..]
        );
    }

    #[test]
    fn bold_and_italic_hundreds_deep_stay_shallow() {
        fn span_depth(s: &[Span]) -> usize {
            s.iter()
                .map(|s| match s {
                    Span::Strong { spans } | Span::Em { spans } | Span::Link { spans, .. } => {
                        1 + span_depth(spans)
                    }
                    _ => 0,
                })
                .max()
                .unwrap_or(0)
        }
        // italic inside italic, a hundred deep: "*a _a *a _a … x … a_ a* a_ a*"
        let text = format!("{}x{}\n", "*a _a ".repeat(50), " a_ a*".repeat(50));
        let got = parse(&text);
        let Some(Block::Para { spans }) = got.first() else {
            panic!("{got:?}")
        };
        assert_eq!(
            span_depth(spans),
            MAX_INLINE,
            "as deep as the limit, and no deeper"
        );
        // what is deeper keeps its text
        let all = all_text(&got);
        assert_eq!(
            (all.matches('a').count(), all.matches('x').count()),
            (200, 1),
            "{all}"
        );
        assert!(serde_json::to_string(&got).is_ok());
        // the same with bold, and with a link around it all
        let text = format!(
            "[{}x{}](https://b.test)\n",
            "**a __a ".repeat(50),
            " a__ a**".repeat(50)
        );
        let got = parse(&text);
        let Some(Block::Para { spans }) = got.first() else {
            panic!("{got:?}")
        };
        assert_eq!(span_depth(spans), MAX_INLINE);
        assert_eq!(all_text(&got).matches('a').count(), 200);
        assert!(
            all_text(&got).ends_with("https://b.test"),
            "the link around it keeps its address"
        );
        // (signs that pair up without nesting, however many, are no depth at all)
        let got = parse(&format!("{}x{}\n", "*_".repeat(400), "_*".repeat(400)));
        let Some(Block::Para { spans }) = got.first() else {
            panic!("{got:?}")
        };
        assert!(span_depth(spans) <= MAX_INLINE && all_text(&got).contains('x'));
    }

    #[test]
    fn a_readme_of_too_many_pieces_is_cut_short_and_says_so() {
        // half a megabyte of two-letter italics: a quarter of a million pieces
        let got = parse(&"*a* ".repeat(MAX_BYTES / 4));
        let n = pieces(&got);
        assert!(n <= MAX_PIECES + 4, "{n}");
        assert!(
            n >= MAX_PIECES / 2,
            "it is cut at the limit, not before: {n}"
        );
        assert_eq!(got.last(), Some(&words(CUT_SHORT)));
        // the same when the pieces are blocks, and inside a quote: the last piece is at the top
        let got = parse(&format!(
            "> start\n{}",
            "> - x\n>\n> para\n>\n".repeat(30_000)
        ));
        assert!(pieces(&got) <= MAX_PIECES + 4, "{}", pieces(&got));
        assert_eq!(got.last(), Some(&words(CUT_SHORT)));
        // a long readme of ordinary size is not cut
        let long = "A paragraph of a readme, with a few words in it.\n\n".repeat(5000);
        let got = parse(&long);
        assert_eq!(got.len(), 5000);
        assert_ne!(got.last(), Some(&words(CUT_SHORT)));
    }

    #[test]
    fn the_biggest_readme_on_one_line_is_read() {
        let got = parse(&"word ".repeat(MAX_BYTES / 5));
        assert_eq!(got.len(), 1);
        let got = parse(&"[".repeat(MAX_BYTES));
        assert!(!got.is_empty());
        let got = parse(&"<".repeat(MAX_BYTES));
        assert!(!got.is_empty());
        let got = parse(&"`".repeat(MAX_BYTES - 1));
        assert!(!got.is_empty());
    }
}
