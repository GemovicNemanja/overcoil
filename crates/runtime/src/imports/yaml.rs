//! YAML in a secret import (`spec/policy/decisions.md`, `decision.secret_import`, YAML in an
//! import): a whole YAML 1.2 file read for its values alone, so an application's own config file
//! imports as it is written. No tag is resolved to a type or acted on, nothing outside the file is
//! loaded, and an alias shares the node its anchor names instead of copying it.
//!
//! A refusal and a miss say where and why, by line and column and by the construct or limit at
//! fault, never with anything the file holds. No type here prints a value: none derives `Debug`
//! over a scalar's text.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use saphyr_parser::{Event, Marker, Parser, ScalarStyle, Span, Tag};

/// The most nodes a document holds, counting every alias as a copy of the node it names. A
/// file of at most 1 MiB writes fewer than this, so only aliases reach it.
pub(crate) const MAX_NODES: u64 = 1_000_000;

/// The deepest a document nests collections, each mapping and sequence one level, counting
/// through aliases.
pub(crate) const MAX_DEPTH: usize = 64;

/// A place in the file: its line and column, each counted from 1, the column in characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct At {
    pub line: usize,
    pub column: usize,
}

impl At {
    fn of(marker: &Marker) -> Self {
        Self {
            line: marker.line(),
            column: marker.col() + 1,
        }
    }

    fn start(span: &Span) -> Self {
        Self::of(&span.start)
    }
}

/// Why the file can't be read: not valid YAML, or a construct or limit the import refuses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Problem {
    /// Not valid YAML 1.2, including text that isn't UTF-8 and an alias with no anchor.
    Syntax,
    /// A second document.
    Documents,
    /// More than [`MAX_NODES`] nodes, counting every alias as a copy.
    Nodes,
    /// Collections nested deeper than [`MAX_DEPTH`], counting through aliases.
    Depth,
    /// Two keys of one mapping with the same text.
    DuplicateKey,
    /// A `<<` key that names something other than a mapping or a sequence of them.
    Merge,
    /// An alias to a node that encloses it.
    Enclosing,
}

/// A file the import can't read, with where reading stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Refused {
    pub problem: Problem,
    pub at: At,
}

/// One node of the document. Its text never reaches a `Debug` or `Display`.
pub(crate) struct Node {
    kind: Kind,
    /// A tag outside the core schema, which the file's own application would act on.
    foreign: bool,
    at: At,
    /// Nodes it holds, itself included, counting every alias as a copy.
    size: u64,
    /// Collection levels it holds, itself included: 0 for a scalar.
    height: usize,
}

enum Kind {
    /// A scalar's text as the file gives it, and whether it is a plain null.
    Scalar {
        text: String,
        null: bool,
    },
    Sequence(Vec<Rc<Node>>),
    Mapping {
        /// Each key with a scalar's text, and its value, in file order.
        entries: Vec<(String, Rc<Node>)>,
        /// The mappings `<<` merges in, in order.
        merges: Vec<Rc<Node>>,
    },
}

/// What a key path reached.
pub(crate) enum Found {
    /// A scalar's text.
    Text(String),
    /// A plain null.
    Null,
    /// A sequence or a mapping.
    Collection,
}

/// Why a key path reached no value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Miss {
    /// The part at this index of the key path isn't there.
    Missing(usize),
    /// A node the path reaches or passes through has a tag outside the core schema.
    Tagged(At),
}

/// A parsed document: its root, or none for a file with no document.
pub(crate) struct Document {
    root: Option<Rc<Node>>,
}

/// A collection being read.
struct Frame {
    anchor: usize,
    foreign: bool,
    at: At,
    size: u64,
    height: usize,
    mapping: bool,
    /// A mapping's key, read before its value.
    key: Option<(Rc<Node>, bool)>,
    items: Vec<Rc<Node>>,
    entries: Vec<(String, Rc<Node>)>,
    merges: Vec<Rc<Node>>,
    seen: HashSet<String>,
}

impl Frame {
    fn new(anchor: usize, tag: Option<&Tag>, at: At, mapping: bool) -> Self {
        Self {
            anchor,
            foreign: foreign(tag),
            at,
            size: 1,
            height: 1,
            mapping,
            key: None,
            items: Vec::new(),
            entries: Vec::new(),
            merges: Vec::new(),
            seen: HashSet::new(),
        }
    }
}

fn foreign(tag: Option<&Tag>) -> bool {
    tag.is_some_and(|tag| !tag.is_yaml_core_schema())
}

fn refused(problem: Problem, at: At) -> Refused {
    Refused { problem, at }
}

/// Parses a file's bytes as one YAML 1.2 document.
pub(crate) fn parse(bytes: &[u8]) -> Result<Document, Refused> {
    let text = std::str::from_utf8(bytes).map_err(|error| {
        let before = &bytes[..error.valid_up_to()];
        let line = before.iter().filter(|&&byte| byte == b'\n').count() + 1;
        let start = before
            .iter()
            .rposition(|&byte| byte == b'\n')
            .map_or(0, |at| at + 1);
        let column = String::from_utf8_lossy(&before[start..]).chars().count() + 1;
        refused(Problem::Syntax, At { line, column })
    })?;
    Builder::default().read(Parser::new_from_str(text))
}

#[derive(Default)]
struct Builder {
    frames: Vec<Frame>,
    anchors: HashMap<usize, Rc<Node>>,
    root: Option<Rc<Node>>,
    documents: usize,
}

impl Builder {
    fn read<'a, T: saphyr_parser::Input>(
        mut self,
        mut parser: Parser<'a, T>,
    ) -> Result<Document, Refused> {
        while let Some(event) = parser.next_event() {
            let (event, span) =
                event.map_err(|error| refused(Problem::Syntax, At::of(error.marker())))?;
            let at = At::start(&span);
            let mapping = matches!(event, Event::MappingStart(..));
            match event {
                Event::StreamEnd => break,
                Event::DocumentStart(_) => {
                    self.documents += 1;
                    if self.documents > 1 {
                        return Err(refused(Problem::Documents, at));
                    }
                }
                Event::Scalar(text, style, anchor, tag) => {
                    let plain = style == ScalarStyle::Plain;
                    let null = plain && matches!(&*text, "" | "~" | "null" | "Null" | "NULL");
                    let node = Rc::new(Node {
                        kind: Kind::Scalar {
                            text: text.into_owned(),
                            null,
                        },
                        foreign: foreign(tag.as_deref()),
                        at,
                        size: 1,
                        height: 0,
                    });
                    self.done(node, anchor, plain, at)?;
                }
                Event::Alias(anchor) => {
                    let node = self
                        .anchors
                        .get(&anchor)
                        .cloned()
                        .ok_or(refused(Problem::Enclosing, at))?;
                    if self.frames.len() + node.height > MAX_DEPTH {
                        return Err(refused(Problem::Depth, at));
                    }
                    self.done(node, 0, false, at)?;
                }
                Event::SequenceStart(anchor, tag) | Event::MappingStart(anchor, tag) => {
                    if self.frames.len() >= MAX_DEPTH {
                        return Err(refused(Problem::Depth, at));
                    }
                    self.frames
                        .push(Frame::new(anchor, tag.as_deref(), at, mapping));
                }
                Event::SequenceEnd | Event::MappingEnd => {
                    let Some(frame) = self.frames.pop() else {
                        return Err(refused(Problem::Syntax, at));
                    };
                    let kind = if frame.mapping {
                        Kind::Mapping {
                            entries: frame.entries,
                            merges: frame.merges,
                        }
                    } else {
                        Kind::Sequence(frame.items)
                    };
                    let node = Rc::new(Node {
                        kind,
                        foreign: frame.foreign,
                        at: frame.at,
                        size: frame.size,
                        height: frame.height,
                    });
                    self.done(node, frame.anchor, false, at)?;
                }
                Event::Nothing | Event::StreamStart | Event::DocumentEnd => {}
            }
        }
        Ok(Document { root: self.root })
    }

    /// A node read whole: its anchor recorded, then the node placed in the collection that
    /// holds it, as a mapping's key, its value or a sequence's item, or as the root.
    fn done(&mut self, node: Rc<Node>, anchor: usize, plain: bool, at: At) -> Result<(), Refused> {
        if anchor != 0 {
            self.anchors.insert(anchor, Rc::clone(&node));
        }
        let Some(frame) = self.frames.last_mut() else {
            if node.size > MAX_NODES {
                return Err(refused(Problem::Nodes, at));
            }
            self.root = Some(node);
            return Ok(());
        };
        frame.size = frame.size.saturating_add(node.size);
        if frame.size > MAX_NODES {
            return Err(refused(Problem::Nodes, at));
        }
        frame.height = frame.height.max(node.height + 1);
        if !frame.mapping {
            frame.items.push(node);
            return Ok(());
        }
        let Some((key, plain_key)) = frame.key.take() else {
            frame.key = Some((node, plain));
            return Ok(());
        };
        let Kind::Scalar { text, .. } = &key.kind else {
            // A collection is never a key a path names.
            return Ok(());
        };
        let text = text.clone();
        if plain_key && text == "<<" {
            return merge(frame, node, key.at);
        }
        if !frame.seen.insert(text.clone()) {
            return Err(refused(Problem::DuplicateKey, key.at));
        }
        frame.entries.push((text, node));
        Ok(())
    }
}

/// A `<<` key's value merged into the mapping: a mapping, or a sequence of them.
fn merge(frame: &mut Frame, value: Rc<Node>, at: At) -> Result<(), Refused> {
    match &value.kind {
        Kind::Mapping { .. } => frame.merges.push(value),
        Kind::Sequence(items)
            if items
                .iter()
                .all(|item| matches!(item.kind, Kind::Mapping { .. })) =>
        {
            frame.merges.extend(items.iter().cloned());
        }
        Kind::Sequence(_) | Kind::Scalar { .. } => return Err(refused(Problem::Merge, at)),
    }
    Ok(())
}

impl Document {
    /// The node a dot-separated key path names.
    pub(crate) fn find(&self, key: &str) -> Result<Found, Miss> {
        let mut node = self.root.as_ref().ok_or(Miss::Missing(0))?;
        for (index, part) in key.split('.').enumerate() {
            if node.foreign {
                return Err(Miss::Tagged(node.at));
            }
            node = member(node, part)?.ok_or(Miss::Missing(index))?;
        }
        if node.foreign {
            return Err(Miss::Tagged(node.at));
        }
        Ok(match &node.kind {
            Kind::Scalar { null: true, .. } => Found::Null,
            Kind::Scalar { text, .. } => Found::Text(text.clone()),
            Kind::Sequence(_) | Kind::Mapping { .. } => Found::Collection,
        })
    }
}

/// A mapping's member named `part`: its own keys first, then each merged mapping's, in order,
/// depth first. The walk is bounded by the document's node count.
fn member<'n>(node: &'n Rc<Node>, part: &str) -> Result<Option<&'n Rc<Node>>, Miss> {
    let mut stack = vec![node];
    while let Some(mapping) = stack.pop() {
        let Kind::Mapping { entries, merges } = &mapping.kind else {
            continue;
        };
        if let Some((_, value)) = entries.iter().find(|(key, _)| key == part) {
            if mapping.foreign {
                return Err(Miss::Tagged(mapping.at));
            }
            return Ok(Some(value));
        }
        stack.extend(merges.iter().rev());
    }
    Ok(None)
}
