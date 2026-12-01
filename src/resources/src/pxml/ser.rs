//! Serialization module for Packed XML.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::io::{self, Seek, SeekFrom, Write};

use base64::Engine;
use smallvec::SmallVec;

use byteorder::{LE, WriteBytesExt};

use super::{DataType, Element, MAGIC, Value};

/// Write the given Packed XML element to the given seekable writer.
///
/// *The content will be written starting from the inital position
/// of the writer.*
pub fn to_writer<W: Write + Seek>(mut writer: W, element: &Element) -> io::Result<()> {
    // Write the magic number.
    writer.write_all(MAGIC)?;
    writer.write_u8(0)?;

    let mut dict = HashMap::new();
    // Walk the entire tree to map each child name to a unique index,
    // each new index is also written to the writer as a cstring.
    write_and_fill_dict(&mut writer, element, &mut dict)?;
    // Write a last empty cstring to mark the end.
    writer.write_u8(0)?;

    // Finally write the root element.
    write_element(&mut writer, element, &dict).map(|_| ())
}

/// Internal function to analyze and fill the node's name dictionary.
fn write_and_fill_dict<'a, W: Write + Seek>(
    writer: &mut W,
    element: &'a Element,
    dict: &mut HashMap<&'a String, u16>,
) -> io::Result<()> {
    for (k, v) in element.iter_children_all() {
        let next_index = dict.len();
        if let Entry::Vacant(v) = dict.entry(k) {
            let index = u16::try_from(next_index).map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidData, "too many element names")
            })?;
            writer.write_all(k.as_bytes())?;
            writer.write_u8(0)?;
            v.insert(index);
        }

        if let Value::Element(child_element) = v {
            write_and_fill_dict(&mut *writer, child_element, &mut *dict)?;
        }
    }

    Ok(())
}

fn write_element<W: Write + Seek>(
    writer: &mut W,
    element: &Element,
    dict: &HashMap<&String, u16>,
) -> io::Result<usize> {
    let self_start_offset = writer.stream_position()?;

    let children = u16::try_from(element.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "too many element children"))?;
    writer.write_u16::<LE>(children)?;

    // Here we write placeholder descriptors, that will be later written.
    // Save the start offset of the element.
    writer.write_u32::<LE>(0)?;
    for _ in 0..children {
        writer.write_u16::<LE>(0)?;
        writer.write_u32::<LE>(0)?;
    }

    // Write element's value.
    let (self_ty, self_len) = write_value(&mut *writer, &element.value, dict)?;
    let mut offset = self_len;

    // Save descriptors for future writes.
    let self_descriptor = calc_data_descriptor(self_ty, offset);
    let mut children_descriptors = SmallVec::<[(u16, u32); 16]>::new();

    // Write element's children.
    for (k, child_value) in element.iter_children_all() {
        let (child_ty, child_len) = write_value(&mut *writer, child_value, dict)?;
        offset += child_len;
        let child_descriptor = calc_data_descriptor(child_ty, offset);
        // NOTE: Dictionary fetching should not panic since we constructed the
        // dictionary depending on
        children_descriptors.push((dict[k], child_descriptor));
    }

    let self_end_offset = writer.stream_position()?;

    // Finally write descriptors 2 octets (children count) after start.
    writer.seek(SeekFrom::Start(self_start_offset + 2))?;
    writer.write_u32::<LE>(self_descriptor)?;
    for (name_index, data) in children_descriptors {
        writer.write_u16::<LE>(name_index)?;
        writer.write_u32::<LE>(data)?;
    }

    // Jump back to the end of the element.
    writer.seek(SeekFrom::Start(self_end_offset))?;

    // Compute total length.
    Ok((self_end_offset - self_start_offset) as usize)
}

/// Internal function to write a value and return the size used to write it.
/// The returned data type is used to compute the data descriptor.
fn write_value<W: Write + Seek>(
    writer: &mut W,
    value: &Value,
    dict: &HashMap<&String, u16>,
) -> io::Result<(DataType, usize)> {
    // Returned length should perfectly match written data.

    match value {
        Value::Element(child_element) => {
            write_element(writer, child_element, dict).map(|len| (DataType::Element, len))
        }
        Value::String(s) => {
            // Here we check if the input can possibly be compressed.
            if !s.is_empty()
                && s.len() % 4 == 0
                && let Ok(compressed) = base64::prelude::BASE64_STANDARD.decode(s.as_bytes())
            {
                writer.write_all(&compressed[..])?;
                return Ok((DataType::CompressedString, compressed.len()));
            }
            writer.write_all(s.as_bytes())?;
            Ok((DataType::String, s.len()))
        }
        &Value::Integer(n) => {
            let len = if n == 0 {
                0 // Zero is optimized out.
            } else if let Ok(n) = i8::try_from(n) {
                writer.write_i8(n)?;
                1
            } else if let Ok(n) = i16::try_from(n) {
                writer.write_i16::<LE>(n)?;
                2
            } else if let Ok(n) = i32::try_from(n) {
                writer.write_i32::<LE>(n)?;
                4
            } else {
                writer.write_i64::<LE>(n)?;
                8
            };
            Ok((DataType::Integer, len))
        }
        &Value::Boolean(b) => {
            // Only write an octet if true.
            if b {
                writer.write_u8(1)?;
            }
            Ok((DataType::Boolean, if b { 1 } else { 0 }))
        }
        Value::Vector(v) => {
            for &comp in v.iter() {
                writer.write_f32::<LE>(comp)?;
            }
            Ok((DataType::Vector, 4 * v.len()))
        }
    }
}

#[inline]
fn calc_data_descriptor(ty: DataType, offset: usize) -> u32 {
    (ty.to_raw() << 28) | (offset as u32 & 0x00FFFFFFF)
}
