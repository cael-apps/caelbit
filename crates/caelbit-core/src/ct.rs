//! Import Cheat Engine tables (.CT files).
//!
//! Brought over: plain addresses, module+offset addresses, pointer chains, value types, groups,
//! hex display, and hotkeys. Auto Assembler scripts and Lua code are NOT imported or run — they
//! are counted so the report can say what was left behind.
//!
//! Cheat Engine stores a pointer's offsets last-first (its loader applies them from the end of the
//! list), so they are reversed here into the order they're applied.

use crate::address::HexNum;
use crate::hotkey::KeyCombo;
use crate::table::{Entry, Hotkey, HotkeyAction, Table};
use crate::util::parse_hex_i64;
use crate::value::ValueType;
use anyhow::{anyhow, Result};
use serde::Serialize;

#[derive(Debug, Default, Clone, Serialize)]
pub struct ImportReport {
    pub imported: usize,
    pub groups: usize,
    pub skipped_scripts: usize,
    pub skipped_other: usize,
    pub has_lua: bool,
    pub notes: Vec<String>,
}

#[derive(Debug)]
pub struct CtImport {
    pub table: Table,
    pub report: ImportReport,
}

fn child<'a>(n: roxmltree::Node<'a, 'a>, name: &str) -> Option<roxmltree::Node<'a, 'a>> {
    n.children()
        .find(|c| c.is_element() && c.tag_name().name() == name)
}

fn child_text(n: roxmltree::Node, name: &str) -> Option<String> {
    child(n, name).map(|c| c.text().unwrap_or("").trim().to_string())
}

fn unquote(s: &str) -> String {
    let t = s.trim();
    t.strip_prefix('"')
        .and_then(|r| r.strip_suffix('"'))
        .unwrap_or(t)
        .to_string()
}

/// A parent's final address written as one expression: base, then "[...]+off" for each pointer step.
fn as_expression(address: &str, offsets: &[HexNum]) -> String {
    let mut e = address.to_string();
    for o in offsets {
        e = if o.0 < 0 {
            format!("[{e}]-0x{:X}", (o.0 as i128).unsigned_abs())
        } else {
            format!("[{e}]+0x{:X}", o.0)
        };
    }
    e
}

fn map_type(vt: &str, signed: bool, unicode: bool) -> Option<ValueType> {
    Some(match vt.trim() {
        "Byte" => {
            if signed {
                ValueType::I8
            } else {
                ValueType::U8
            }
        }
        "2 Bytes" => {
            if signed {
                ValueType::I16
            } else {
                ValueType::U16
            }
        }
        "4 Bytes" => {
            if signed {
                ValueType::I32
            } else {
                ValueType::U32
            }
        }
        "8 Bytes" => {
            if signed {
                ValueType::I64
            } else {
                ValueType::U64
            }
        }
        "Float" => ValueType::F32,
        "Double" => ValueType::F64,
        "String" => {
            if unicode {
                ValueType::Utf16
            } else {
                ValueType::String
            }
        }
        "Array of byte" => ValueType::Bytes,
        _ => return None,
    })
}

fn map_action(text: &str) -> Option<HotkeyAction> {
    Some(match text.trim() {
        "Toggle Activation"
        | "Toggle Activation Allow Increase"
        | "Toggle Activation Allow Decrease" => HotkeyAction::ToggleFreeze,
        "Activate" => HotkeyAction::Freeze,
        "Deactivate" => HotkeyAction::Unfreeze,
        "Set Value" => HotkeyAction::Set,
        "Increase Value" => HotkeyAction::Increase,
        "Decrease Value" => HotkeyAction::Decrease,
        _ => return None,
    })
}

/// How deep the parts of a `.CT` file may be inside each other. A group inside a group is two
/// parts, so this is a good 250 groups deep. Reading the file takes some of the program's stack for
/// every level, in the XML reader and here, so a file that goes on forever would end CaelBit.
const MAX_NESTED: usize = 512;

/// Whether more than `limit` elements of this XML are open at once anywhere in it. It only counts:
/// whether the text is good XML is for the XML reader to say, and where it isn't, this may count
/// too many but never too few.
fn nested_deeper_than(xml: &str, limit: usize) -> bool {
    let b = xml.as_bytes();
    let after = |from: usize, end: &str| -> usize {
        memchr::memmem::find(&b[from..], end.as_bytes()).map_or(b.len(), |i| from + i + end.len())
    };
    let (mut i, mut open) = (0, 0usize);
    while let Some(at) = memchr::memchr(b'<', &b[i.min(b.len())..]) {
        i += at;
        let rest = &b[i..];
        if rest.starts_with(b"<!--") {
            i = after(i + 4, "-->");
        } else if rest.starts_with(b"<![CDATA[") {
            i = after(i + 9, "]]>");
        } else if rest.starts_with(b"<?") {
            i = after(i + 2, "?>");
        } else if rest.starts_with(b"</") {
            open = open.saturating_sub(1);
            i = after(i + 2, ">");
        } else {
            // a start tag: it ends at the first ">" that isn't inside quotes
            let mut quote = None;
            let mut end = i + 1;
            while let Some(&c) = b.get(end) {
                match quote {
                    Some(q) if c == q => quote = None,
                    Some(_) => {}
                    None if c == b'>' => break,
                    None if c == b'"' || c == b'\'' => quote = Some(c),
                    None => {}
                }
                end += 1;
            }
            if b[end - 1] != b'/' {
                open += 1;
                if open > limit {
                    return true;
                }
            }
            i = end;
        }
    }
    false
}

struct Walker {
    table: Table,
    report: ImportReport,
}

impl Walker {
    fn entries(&mut self, list: roxmltree::Node, group: Option<&str>, parent: Option<&str>) {
        for e in list
            .children()
            .filter(|c| c.is_element() && c.tag_name().name() == "CheatEntry")
        {
            self.entry(e, group, parent);
        }
    }

    fn entry(&mut self, e: roxmltree::Node, group: Option<&str>, parent: Option<&str>) {
        let name = child_text(e, "Description")
            .map(|d| unquote(&d))
            .filter(|d| !d.is_empty())
            .unwrap_or_else(|| "(no name)".into());
        let vtype = child_text(e, "VariableType").unwrap_or_default();
        let is_group = child_text(e, "GroupHeader").as_deref() == Some("1");
        let address_raw = child_text(e, "Address").unwrap_or_default();
        let children = child(e, "CheatEntries");

        // offsets: stored last-first, so reverse them
        let mut offsets: Vec<HexNum> = Vec::new();
        let mut bad_offset = false;
        if let Some(os) = child(e, "Offsets") {
            for o in os
                .children()
                .filter(|c| c.is_element() && c.tag_name().name() == "Offset")
            {
                match parse_hex_i64(o.text().unwrap_or("")) {
                    Some(v) => offsets.push(HexNum(v)),
                    None => bad_offset = true,
                }
            }
        }
        offsets.reverse();

        // "+10" addresses are relative to the parent entry's address
        let address = match parent {
            Some(p) if address_raw.starts_with(['+', '-']) => format!("{p}{address_raw}"),
            _ => address_raw.clone(),
        };
        let my_expr = if address.is_empty() {
            None
        } else {
            Some(as_expression(&address, &offsets))
        };

        let sub_group = if is_group || (vtype.is_empty() && children.is_some()) {
            self.report.groups += 1;
            Some(match group {
                Some(g) => format!("{g} / {name}"),
                None => name.clone(),
            })
        } else {
            None
        };

        if vtype == "Auto Assembler Script" {
            self.report.skipped_scripts += 1;
        } else if !vtype.is_empty() && !is_group {
            let signed = child_text(e, "ShowAsSigned").as_deref() == Some("1");
            let unicode = child_text(e, "Unicode").as_deref() == Some("1");
            match map_type(&vtype, signed, unicode) {
                None => {
                    self.report.skipped_other += 1;
                    self.report
                        .notes
                        .push(format!("\"{name}\": type \"{vtype}\" isn't supported"));
                }
                Some(_) if address.is_empty() => {
                    self.report.skipped_other += 1;
                    self.report.notes.push(format!("\"{name}\" has no address"));
                }
                Some(_) if bad_offset => {
                    self.report.skipped_other += 1;
                    self.report.notes.push(format!(
                        "\"{name}\" uses offsets that aren't plain numbers (script symbols)"
                    ));
                }
                Some(vt) => {
                    let mut en = Entry::new(&name, vt, &address);
                    en.offsets = offsets.clone();
                    en.group = group.map(|g| g.to_string());
                    en.hex = child_text(e, "ShowAsHex").as_deref() == Some("1");
                    en.length = match vt {
                        ValueType::String | ValueType::Utf16 => child_text(e, "Length")
                            .and_then(|l| l.parse::<u32>().ok())
                            .map(|l| if vt == ValueType::Utf16 { l * 2 } else { l }),
                        ValueType::Bytes => {
                            child_text(e, "ByteLength").and_then(|l| l.parse().ok())
                        }
                        _ => None,
                    };
                    if let Some(hks) = child(e, "Hotkeys") {
                        for hk in hks
                            .children()
                            .filter(|c| c.is_element() && c.tag_name().name() == "Hotkey")
                        {
                            let action = child_text(hk, "Action").and_then(|a| map_action(&a));
                            let keys: Vec<u32> = child(hk, "Keys")
                                .map(|ks| {
                                    ks.children()
                                        .filter(|c| c.is_element())
                                        .filter_map(|k| {
                                            k.text().and_then(|t| t.trim().parse().ok())
                                        })
                                        .collect()
                                })
                                .unwrap_or_default();
                            match (action, KeyCombo::from_vk_list(&keys)) {
                                (Some(action), Some(combo)) => en.hotkeys.push(Hotkey {
                                    keys: combo.to_string(),
                                    action,
                                    value: child_text(hk, "Value").filter(|v| !v.is_empty()),
                                }),
                                _ => self
                                    .report
                                    .notes
                                    .push(format!("\"{name}\": a hotkey couldn't be converted")),
                            }
                        }
                    }
                    self.table.entries.push(en);
                    self.report.imported += 1;
                }
            }
        }

        if let Some(ch) = children {
            let g = sub_group.as_deref().or(group);
            self.entries(ch, g, my_expr.as_deref().or(parent));
        }
    }
}

/// Convert the text of a .CT file into a table.
pub fn import(xml: &str, table_name: &str) -> Result<CtImport> {
    if nested_deeper_than(xml, MAX_NESTED) {
        return Err(anyhow!(
            "This file isn't a readable Cheat Engine table (it has more than {MAX_NESTED} parts inside each other)"
        ));
    }
    let doc = roxmltree::Document::parse(xml)
        .map_err(|e| anyhow!("This file isn't a readable Cheat Engine table ({e})"))?;
    let root = doc.root_element();
    if root.tag_name().name() != "CheatTable" {
        return Err(anyhow!("This file isn't a Cheat Engine table"));
    }
    let mut w = Walker {
        table: Table {
            name: table_name.to_string(),
            ..Default::default()
        },
        report: ImportReport::default(),
    };
    if let Some(list) = child(root, "CheatEntries") {
        w.entries(list, None, None);
    }
    w.report.has_lua = child(root, "LuaScript")
        .map(|l| !l.text().unwrap_or("").trim().is_empty())
        .unwrap_or(false);
    if w.report.skipped_scripts > 0 {
        w.report.notes.insert(0, format!("{} Auto Assembler script(s) were left out. They change the game's code, which CaelBit doesn't do.", w.report.skipped_scripts));
    }
    if w.report.has_lua {
        w.report
            .notes
            .insert(0, "The table's Lua script was not imported or run.".into());
    }
    Ok(CtImport {
        table: w.table,
        report: w.report,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A table whose entries are inside each other this deep, with `around` in every level.
    fn nested(n: usize, around: &str) -> String {
        let open = format!("<CheatEntries><CheatEntry>{around}<Description>\"a\"</Description><VariableType>4 Bytes</VariableType><Address>+8</Address>");
        format!(
            "<CheatTable>{}{}</CheatTable>",
            open.repeat(n),
            "</CheatEntry></CheatEntries>".repeat(n)
        )
    }

    #[test]
    fn a_file_nested_absurdly_deep_is_refused() {
        // any element will do: the file is read before its names are looked at. These only look
        // as if they were closed at once, which must not hide how deep they go.
        let others = |start: &str| {
            let (open, close) = (start.repeat(200_000), "</x>".repeat(200_000));
            format!("<CheatTable>{open}{close}</CheatTable>")
        };
        for deep in [
            nested(5_000, ""),
            nested(200_000, ""),
            others("<x y='/>'>"),
            others("<x y=\"'/>\">"),
            "<a>".repeat(200_000),
        ] {
            let said = import(&deep, "t").expect_err("refused").to_string();
            assert!(said.contains("inside each other"), "{said}");
        }
    }

    #[test]
    fn what_only_looks_nested_is_read() {
        // deeper than any real table, and things that aren't an element that stays open
        let odd = "<!-- <a><a> --><![CDATA[<a><a>]]><?pi <a><a>?><a b='>' c=\"/>\"/><d e='/'></d >";
        let t = import(&nested(150, odd), "t").unwrap();
        assert_eq!(t.report.imported, 150);
        let flat = format!(
            "<CheatTable><CheatEntries>{}</CheatEntries></CheatTable>",
            "<CheatEntry><Description>a</Description><VariableType>Byte</VariableType><Address>10</Address></CheatEntry>".repeat(5_000)
        );
        assert_eq!(import(&flat, "t").unwrap().report.imported, 5_000);
    }

    const SAMPLE: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<CheatTable CheatEngineTableVersion="45">
  <CheatEntries>
    <CheatEntry>
      <ID>1</ID>
      <Description>"Player"</Description>
      <Options moHideChildren="1"/>
      <GroupHeader>1</GroupHeader>
      <CheatEntries>
        <CheatEntry>
          <ID>2</ID>
          <Description>"Gold"</Description>
          <VariableType>4 Bytes</VariableType>
          <Address>"game.exe"+00AB6884</Address>
          <Offsets>
            <Offset>18</Offset>
            <Offset>40</Offset>
          </Offsets>
          <Hotkeys>
            <Hotkey>
              <Action>Set Value</Action>
              <Keys><Key>17</Key><Key>112</Key></Keys>
              <Value>99999</Value>
              <ID>0</ID>
            </Hotkey>
          </Hotkeys>
        </CheatEntry>
        <CheatEntry>
          <ID>3</ID>
          <Description>"Health"</Description>
          <ShowAsSigned>1</ShowAsSigned>
          <VariableType>Float</VariableType>
          <Address>0123ABCD</Address>
        </CheatEntry>
      </CheatEntries>
    </CheatEntry>
    <CheatEntry>
      <ID>4</ID>
      <Description>"Infinite ammo"</Description>
      <VariableType>Auto Assembler Script</VariableType>
      <AssemblerScript>[ENABLE]
nop</AssemblerScript>
    </CheatEntry>
    <CheatEntry>
      <ID>5</ID>
      <Description>"Base"</Description>
      <VariableType>8 Bytes</VariableType>
      <Address>game.exe+100</Address>
      <Offsets><Offset>20</Offset></Offsets>
      <CheatEntries>
        <CheatEntry>
          <ID>6</ID>
          <Description>"Child"</Description>
          <VariableType>2 Bytes</VariableType>
          <Address>+8</Address>
        </CheatEntry>
      </CheatEntries>
    </CheatEntry>
    <CheatEntry>
      <ID>7</ID>
      <Description>"Name"</Description>
      <VariableType>String</VariableType>
      <Length>12</Length>
      <Unicode>1</Unicode>
      <Address>pPlayer+30</Address>
    </CheatEntry>
  </CheatEntries>
  <LuaScript>print("hi")</LuaScript>
</CheatTable>"#;

    #[test]
    fn imports_sample() {
        let r = import(SAMPLE, "Sample").unwrap();
        let t = &r.table;
        assert_eq!(r.report.imported, 5);
        assert_eq!(r.report.skipped_scripts, 1);
        assert!(r.report.has_lua);
        let gold = &t.entries[0];
        assert_eq!(gold.name, "Gold");
        assert_eq!(gold.value_type, ValueType::U32);
        assert_eq!(gold.address.as_deref(), Some("\"game.exe\"+00AB6884"));
        assert_eq!(
            gold.offsets,
            vec![HexNum(0x40), HexNum(0x18)],
            "offsets reversed into applied order"
        );
        assert_eq!(gold.group.as_deref(), Some("Player"));
        assert_eq!(gold.hotkeys[0].keys, "Ctrl+F1");
        assert_eq!(gold.hotkeys[0].action, HotkeyAction::Set);
        assert_eq!(gold.hotkeys[0].value.as_deref(), Some("99999"));
        assert_eq!(t.entries[1].value_type, ValueType::F32);
        let child = t.entries.iter().find(|e| e.name == "Child").unwrap();
        assert_eq!(child.address.as_deref(), Some("[game.exe+100]+0x20+8"));
        let name = t.entries.iter().find(|e| e.name == "Name").unwrap();
        assert_eq!(name.value_type, ValueType::Utf16);
        assert_eq!(name.length, Some(24));
    }

    #[test]
    fn resolves_with_fake_process() {
        use crate::address::{resolve, AddrCtx};
        use crate::fake::FakeProcess;
        let fp = FakeProcess::new();
        fp.add_module("game.exe", 0x140000000, 0x1000000);
        fp.add_region(
            0x20000000,
            0x10000,
            true,
            crate::process::RegionKind::Private,
        );
        // CE order in file: 18, 40  => applied: +0x40 then +0x18
        fp.write_ptr(0x140AB6884, 0x20000000);
        fp.write_ptr(0x20000040, 0x20001000);
        fp.write_u32(0x20001018, 31337);
        let r = import(SAMPLE, "Sample").unwrap();
        let gold = &r.table.entries[0];
        let mut ctx = AddrCtx::new(&fp);
        let a = resolve(
            &fp,
            &mut ctx,
            gold.address.as_deref(),
            None,
            &gold.offsets_i64(),
        )
        .unwrap();
        assert_eq!(a, 0x20001018);
        assert_eq!(fp.read_u32(a), 31337);
    }
}
