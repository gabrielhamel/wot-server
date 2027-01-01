//! Read only the module-level literals and names used by the result declarations.
//! No imports, calls or client code are executed.

use anyhow::{Context, Result, bail, ensure};
use byteorder::{LittleEndian as Le, ReadBytesExt};

struct Constants<'a> {
    input: &'a [u8],
    interned: Vec<&'a str>,
}

impl<'a> Constants<'a> {
    fn bytes(&mut self) -> Result<&'a [u8]> {
        let size = self.input.read_u32::<Le>()? as usize;
        let (bytes, rest) = self
            .input
            .split_at_checked(size)
            .context("Truncated Python literal")?;
        self.input = rest;
        Ok(bytes)
    }

    fn tuple(&mut self, depth: u8) -> Result<Vec<String>> {
        ensure!(depth <= 14, "Nested result constants");
        let size = self.input.read_u32::<Le>()?;
        ensure!(size <= 4096, "Oversized result constants");
        (0..size).map(|_| self.literal(depth + 1)).collect()
    }

    fn literal(&mut self, depth: u8) -> Result<String> {
        Ok(match self.input.read_u8()? {
            b'c' => {
                self.code(depth)?;
                String::new()
            }
            b'(' => format!("({})", self.tuple(depth)?.join(", ")),
            b'N' => "None".to_owned(),
            b'i' => self.input.read_i32::<Le>()?.to_string(),
            b'g' => format!("{:?}", self.input.read_f64::<Le>()?),
            b'l' => {
                let digits = self.input.read_i32::<Le>()?;
                ensure!((0..=3).contains(&digits), "Unexpected long literal");
                let mut value = 0u64;
                for shift in 0..digits {
                    value |= u64::from(self.input.read_u16::<Le>()?) << (15 * shift);
                }
                value.to_string()
            }
            b't' => {
                let value = std::str::from_utf8(self.bytes()?)?;
                ensure!(value.len() <= 256, "Oversized interned result name");
                self.interned.push(value);
                value.to_owned()
            }
            b's' => std::str::from_utf8(self.bytes()?)?.to_owned(),
            b'R' => self
                .interned
                .get(self.input.read_u32::<Le>()? as usize)
                .context("Invalid interned Python name")?
                .to_string(),
            tag => bail!("Unsupported result literal {tag}"),
        })
    }

    fn code(&mut self, depth: u8) -> Result<()> {
        ensure!(depth < 14, "Nested result functions");
        self.input = self.input.get(16..).context("Truncated Python function")?;
        self.skip_bytes()?;
        for _ in 0..7 {
            self.literal(depth + 1)?;
        }
        self.input.read_u32::<Le>()?;
        self.skip_bytes()
    }

    fn skip_bytes(&mut self) -> Result<()> {
        ensure!(self.input.read_u8()? == b's', "Expected Python string");
        self.bytes()?;
        Ok(())
    }

    fn module(input: &'a [u8]) -> Result<(Self, &'a [u8])> {
        ensure!(
            input.starts_with(b"\x03\xf3\r\n") && input.get(8) == Some(&b'c'),
            "Unexpected Python module header"
        );
        let mut reader = Constants {
            input: input.get(25..).context("Truncated code object")?,
            interned: Vec::new(),
        };
        ensure!(
            reader.input.read_u8()? == b's',
            "Missing module declarations"
        );
        let instructions = reader.bytes()?;
        ensure!(reader.input.read_u8()? == b'(', "Missing module constants");
        Ok((reader, instructions))
    }
}

pub(super) fn check_details(input: &[u8]) -> Result<()> {
    let (mut reader, mut instructions) = Constants::module(input)?;
    let constants = reader.tuple(0)?;
    let mut fields = Vec::new();
    while !instructions.is_empty() {
        let opcode = instructions.read_u8()?;
        let arg = if opcode < 90 {
            0
        } else {
            instructions.read_u16::<Le>()? as usize
        };
        if opcode == 100 {
            let field = constants.get(arg).context("Invalid interaction field")?;
            ensure!(field.len() <= 256, "Oversized interaction field");
            fields.push(field);
        } else if opcode == 102 && arg == 24 && fields.len() == arg {
            let layout = fields
                .iter()
                .filter_map(|field| field.trim_start_matches('(').split_once(", "))
                .filter_map(|(name, rest)| {
                    rest.split_once(',')
                        .map(|(format, _)| format!("{name}:{format}"))
                })
                .collect::<Vec<_>>()
                .join(" ");
            ensure!(
                layout
                    == concat!(
                        "spotted:B deathReason:b directHits:H directEnemyHits:H explosionHits:H piercings:H ",
                        "piercingEnemyHits:H damageDealt:I damageAssistedTrack:H damageAssistedRadio:H ",
                        "damageAssistedStun:H damageAssistedSmoke:H damageAssistedInspire:H crits:I fire:H ",
                        "stunNum:H stunDuration:f damageBlockedByArmor:I damageReceived:H rickochetsReceived:H ",
                        "noDamageDirectHitsReceived:H targetKills:B directHitsReceived:H damageRamming:I"
                    ),
                "Unsupported vehicle interaction detail layout"
            );
            return Ok(());
        } else {
            fields.clear();
        }
    }
    bail!("Missing vehicle interaction detail layout")
}

pub(super) fn declarations(
    input: &[u8],
    mut visit: impl FnMut(&[&str], bool) -> Result<()>,
) -> Result<()> {
    let (mut reader, mut instructions) = Constants::module(input)?;
    let constants = reader.tuple(0)?;
    ensure!(
        reader.input.read_u8()? == b'(',
        "Missing Python module names"
    );
    let names = reader.tuple(0)?;
    let mut field = Vec::new();
    let mut battle_pass = false;
    while !instructions.is_empty() {
        let opcode = instructions.read_u8()?;
        let arg = if opcode < 90 {
            0
        } else {
            instructions.read_u16::<Le>()? as usize
        };
        match opcode {
            90 => {
                if names.get(arg).is_some_and(|s| s == "BATTLE_RESULTS") {
                    battle_pass = true;
                }
                field.clear();
            }
            100 => field.push(
                constants
                    .get(arg)
                    .context("Unknown Python constant")?
                    .as_str(),
            ),
            101 | 106 if !field.is_empty() => {
                field.push(names.get(arg).context("Unknown Python name")?.as_str())
            }
            102 if arg == 6 => {
                ensure!(
                    field.iter().all(|s| s.len() <= 256),
                    "Oversized battle result field"
                );
                visit(&field, battle_pass)?;
                field.clear();
            }
            102 => field.push("tuple"),
            103 if arg == 0 => field.push("[]"),
            103 if arg == 1 => field.push("list"),
            105 if arg == 0 => field.push("{}"),
            131 => field.push("call"),
            20 => field.push("*"),
            1 | 83 | 108 | 109 => field.clear(),
            _ if field.is_empty() => (),
            _ => bail!("Unexpected result declaration opcode {opcode}"),
        }
    }
    Ok(())
}
