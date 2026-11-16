//! Parser for `makemkvcon --robot` output.
//!
//! Each line is `PREFIX:field,field,...`. String fields are double-quoted with
//! backslash escapes. Layouts follow
//! <https://www.makemkv.com/developers/usage.txt>, with two differences seen in
//! real output: the title-count line is spelled `TCOUNT` (the document says
//! `TCOUT`), and `DRV` carries a trailing device path.

use serde::{Deserialize, Serialize};

/// One parsed line of robot output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RobotLine {
    /// `MSG:code,flags,count,message,format,param0,...`
    Message {
        code: u32,
        flags: u32,
        text: String,
        params: Vec<String>,
    },
    /// `PRGC:code,id,name` — name of the current sub-task.
    CurrentTask { code: u32, id: u32, name: String },
    /// `PRGT:code,id,name` — name of the overall task.
    TotalTask { code: u32, id: u32, name: String },
    /// `PRGV:current,total,max` — progress bars; both run from 0 to `max`.
    Progress { current: u32, total: u32, max: u32 },
    /// `DRV:index,state,enabled,flags,drive name,disc name[,device]`
    Drive {
        index: u32,
        state: u32,
        enabled: u32,
        flags: u32,
        drive_name: String,
        disc_name: String,
        device: Option<String>,
    },
    /// `TCOUNT:count`
    TitleCount(u32),
    /// `CINFO:attribute,code,value` — disc attribute.
    DiscInfo { attr: u32, code: u32, value: String },
    /// `TINFO:title,attribute,code,value` — title attribute.
    TitleInfo {
        title: u32,
        attr: u32,
        code: u32,
        value: String,
    },
    /// `SINFO:title,stream,attribute,code,value` — stream attribute.
    StreamInfo {
        title: u32,
        stream: u32,
        attr: u32,
        code: u32,
        value: String,
    },
    /// Anything that does not match a known layout. Kept so callers can log it;
    /// never an error, so a format change in MakeMKV degrades instead of failing.
    Unrecognized(String),
}

/// Parse one line of robot output. Trailing line endings are ignored.
pub fn parse_line(raw: &str) -> RobotLine {
    let line = raw.trim_end_matches(['\r', '\n']);
    parse_known(line).unwrap_or_else(|| RobotLine::Unrecognized(line.to_owned()))
}

fn parse_known(line: &str) -> Option<RobotLine> {
    let (prefix, rest) = line.split_once(':')?;
    let fields = split_fields(rest);
    let num = |i: usize| -> Option<u32> { fields.get(i)?.trim().parse().ok() };
    let text = |i: usize| -> Option<String> { fields.get(i).cloned() };

    Some(match prefix {
        "MSG" => RobotLine::Message {
            code: num(0)?,
            flags: num(1)?,
            text: text(3)?,
            params: fields.iter().skip(5).cloned().collect(),
        },
        "PRGC" => RobotLine::CurrentTask {
            code: num(0)?,
            id: num(1)?,
            name: text(2)?,
        },
        "PRGT" => RobotLine::TotalTask {
            code: num(0)?,
            id: num(1)?,
            name: text(2)?,
        },
        "PRGV" => RobotLine::Progress {
            current: num(0)?,
            total: num(1)?,
            max: num(2)?,
        },
        "DRV" => RobotLine::Drive {
            index: num(0)?,
            state: num(1)?,
            enabled: num(2)?,
            flags: num(3)?,
            drive_name: text(4)?,
            disc_name: text(5)?,
            device: text(6).filter(|d| !d.is_empty()),
        },
        "TCOUNT" | "TCOUT" => RobotLine::TitleCount(num(0)?),
        "CINFO" => RobotLine::DiscInfo {
            attr: num(0)?,
            code: num(1)?,
            value: text(2)?,
        },
        "TINFO" => RobotLine::TitleInfo {
            title: num(0)?,
            attr: num(1)?,
            code: num(2)?,
            value: text(3)?,
        },
        "SINFO" => RobotLine::StreamInfo {
            title: num(0)?,
            stream: num(1)?,
            attr: num(2)?,
            code: num(3)?,
            value: text(4)?,
        },
        _ => return None,
    })
}

/// Split a comma-separated field list, honouring double quotes and backslash
/// escapes inside quoted fields.
fn split_fields(s: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut chars = s.chars();

    while let Some(c) = chars.next() {
        match c {
            '"' => in_quotes = !in_quotes,
            '\\' if in_quotes => match chars.next() {
                Some('n') => current.push('\n'),
                Some('r') => current.push('\r'),
                Some('t') => current.push('\t'),
                Some(other) => current.push(other),
                None => current.push('\\'),
            },
            ',' if !in_quotes => fields.push(std::mem::take(&mut current)),
            other => current.push(other),
        }
    }
    fields.push(current);
    fields
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_quoted_fields_with_commas_and_escapes() {
        assert_eq!(
            split_fields(r#"1,"a, b","say \"hi\"","back\\slash",plain"#),
            vec!["1", "a, b", "say \"hi\"", "back\\slash", "plain"]
        );
    }

    #[test]
    fn parses_message_with_params() {
        let line = r#"MSG:5036,260,1,"Copy complete. 1 titles saved.","Copy complete. %1 titles saved.","1""#;
        assert_eq!(
            parse_line(line),
            RobotLine::Message {
                code: 5036,
                flags: 260,
                text: "Copy complete. 1 titles saved.".into(),
                params: vec!["1".into()],
            }
        );
    }

    #[test]
    fn parses_progress_lines() {
        assert_eq!(
            parse_line("PRGV:1234,5678,65536\n"),
            RobotLine::Progress {
                current: 1234,
                total: 5678,
                max: 65536
            }
        );
        assert_eq!(
            parse_line(r#"PRGC:5017,0,"Saving to MKV file""#),
            RobotLine::CurrentTask {
                code: 5017,
                id: 0,
                name: "Saving to MKV file".into()
            }
        );
        assert_eq!(
            parse_line(r#"PRGT:5024,0,"Saving all titles to MKV files""#),
            RobotLine::TotalTask {
                code: 5024,
                id: 0,
                name: "Saving all titles to MKV files".into()
            }
        );
    }

    #[test]
    fn parses_drive_with_and_without_device() {
        assert_eq!(
            parse_line(
                r#"DRV:0,2,999,1,"DVD+R-DL ASUS SDRW-08U9M-U A114","BRIDGET_JONES_DIARY","/dev/rdisk5""#
            ),
            RobotLine::Drive {
                index: 0,
                state: 2,
                enabled: 999,
                flags: 1,
                drive_name: "DVD+R-DL ASUS SDRW-08U9M-U A114".into(),
                disc_name: "BRIDGET_JONES_DIARY".into(),
                device: Some("/dev/rdisk5".into()),
            }
        );
        assert_eq!(
            parse_line(r#"DRV:1,256,999,0,"","","""#),
            RobotLine::Drive {
                index: 1,
                state: 256,
                enabled: 999,
                flags: 0,
                drive_name: String::new(),
                disc_name: String::new(),
                device: None,
            }
        );
    }

    #[test]
    fn parses_info_lines() {
        assert_eq!(parse_line("TCOUNT:4"), RobotLine::TitleCount(4));
        assert_eq!(parse_line("TCOUT:4"), RobotLine::TitleCount(4));
        assert_eq!(
            parse_line(r#"CINFO:2,0,"Bridget Jones's Diary""#),
            RobotLine::DiscInfo {
                attr: 2,
                code: 0,
                value: "Bridget Jones's Diary".into()
            }
        );
        assert_eq!(
            parse_line(r#"TINFO:0,9,0,"1:33:07""#),
            RobotLine::TitleInfo {
                title: 0,
                attr: 9,
                code: 0,
                value: "1:33:07".into()
            }
        );
        assert_eq!(
            parse_line(r#"SINFO:0,1,3,0,"eng""#),
            RobotLine::StreamInfo {
                title: 0,
                stream: 1,
                attr: 3,
                code: 0,
                value: "eng".into()
            }
        );
    }

    #[test]
    fn unknown_or_malformed_lines_are_kept_not_rejected() {
        for line in ["", "garbage", "XYZ:1,2,3", "PRGV:a,b,c", "TINFO:0,9"] {
            assert_eq!(parse_line(line), RobotLine::Unrecognized(line.to_owned()));
        }
    }
}
