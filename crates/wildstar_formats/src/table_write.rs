//! Appending a row to a `.tbl` game table and a string to a language `.bin`.
//!
//! TBL: 96 byte header, field list, fixed size rows, then a lookup of one i32
//! row index per id (-1 = none). LTEX: header, (id, character offset) records
//! sorted by id, then the UTF-16 texts. Both end padded to 16 bytes.

const HEADER: usize = 96;

fn long(b: &[u8], at: usize) -> Result<usize, String> {
    b.get(at..at + 8)
        .map(|v| u64::from_le_bytes(v.try_into().unwrap()) as usize)
        .filter(|&v| v <= b.len())
        .ok_or_else(|| "truncated header".into())
}

fn put_long(b: &mut [u8], at: usize, value: usize) {
    b[at..at + 8].copy_from_slice(&(value as u64).to_le_bytes());
}

fn align16(v: usize) -> usize {
    v.div_ceil(16) * 16
}

/// A copy of the row `template` with a new id, one above the highest, and the
/// 4 byte fields of `set` as (field index, value). Returns the file and the id.
/// Only tables without text columns are supported.
pub fn append_row(tbl: &[u8], template: u32, set: &[(usize, u32)]) -> Result<(Vec<u8>, u32), String> {
    if tbl.get(..4) != Some(b"LBTD") {
        return Err("not a TBL file".into());
    }
    // Header counts: record size, field count, rows, row bytes, rows at, ids, lookup at.
    let (size, fields, rows) = (long(tbl, 24)?, long(tbl, 32)?, long(tbl, 48)?);
    let (rows_at, ids, lookup_at) = (long(tbl, 64)?, long(tbl, 72)?, long(tbl, 80)?);
    if size != fields * 4 {
        return Err("only tables of 4 byte fields can be extended".into());
    }
    let start = HEADER + rows_at;
    let body = tbl.get(..start + rows * size).ok_or("TBL rows are truncated")?;
    let lookup = tbl.get(HEADER + lookup_at..HEADER + lookup_at + ids * 4).ok_or("TBL lookup is truncated")?;
    let at = lookup.get(template as usize * 4..template as usize * 4 + 4)
        .map(|v| i32::from_le_bytes(v.try_into().unwrap()))
        .filter(|&row| row >= 0 && (row as usize) < rows)
        .ok_or_else(|| format!("row {template} is not in the table"))? as usize;
    let id = ids as u32;
    let mut row = body[start + at * size..start + at * size + size].to_vec();
    for &(field, value) in set.iter().chain([&(0, id)]) {
        row.get_mut(field * 4..field * 4 + 4).ok_or("no such field")?
            .copy_from_slice(&value.to_le_bytes());
    }
    let mut out = body.to_vec();
    out.extend_from_slice(&row);
    let total = (rows + 1) * size;
    out.resize(start + align16(total), 0);
    put_long(&mut out, 48, rows + 1);
    put_long(&mut out, 56, total);
    put_long(&mut out, 72, ids + 1);
    put_long(&mut out, 80, rows_at + align16(total));
    out.extend_from_slice(lookup);
    out.extend_from_slice(&(rows as i32).to_le_bytes());
    out.resize(align16(out.len()), 0);
    Ok((out, id))
}

/// Where each field starts in a row; `None` for fields that are not 4 bytes.
/// Field descriptors are 24 bytes each with the type at 16.
fn offsets(tbl: &[u8], fields: usize) -> Result<Vec<Option<usize>>, String> {
    let at = HEADER + long(tbl, 40)?;
    let mut position = 0;
    (0..fields).map(|i| {
        let kind = tbl.get(at + i * 24 + 16..at + i * 24 + 18).ok_or("TBL fields are truncated")?;
        Ok(match u16::from_le_bytes([kind[0], kind[1]]) {
            3 | 4 | 11 => { position += 4; Some(position - 4) }
            20 => { position += 8; None }
            // Text offsets are 8 byte aligned within the row.
            130 => { if position % 8 != 0 { position += 4; } position += 8; None }
            other => return Err(format!("unsupported field type {other}")),
        })
    }).collect()
}

/// The table with the 4 byte fields of `set` changed in the row `id`.
pub fn set_row(tbl: &[u8], id: u32, set: &[(usize, u32)]) -> Result<Vec<u8>, String> {
    if tbl.get(..4) != Some(b"LBTD") {
        return Err("not a TBL file".into());
    }
    let (size, fields, rows) = (long(tbl, 24)?, long(tbl, 32)?, long(tbl, 48)?);
    let (rows_at, ids, lookup_at) = (long(tbl, 64)?, long(tbl, 72)?, long(tbl, 80)?);
    let start = HEADER + rows_at;
    let at = tbl.get(HEADER + lookup_at..HEADER + lookup_at + ids * 4)
        .and_then(|lookup| lookup.get(id as usize * 4..id as usize * 4 + 4))
        .map(|v| i32::from_le_bytes(v.try_into().unwrap()))
        .filter(|&row| row >= 0 && (row as usize) < rows)
        .ok_or_else(|| format!("row {id} is not in the table"))? as usize;
    let offsets: Vec<Option<usize>> = if size == fields * 4 {
        (0..fields).map(|i| Some(i * 4)).collect()
    } else {
        offsets(tbl, fields)?
    };
    let mut out = tbl.to_vec();
    let row = out.get_mut(start + at * size..start + at * size + size).ok_or("TBL rows are truncated")?;
    for &(field, value) in set {
        if field == 0 {
            return Err("the id of a row does not change".into());
        }
        let at = offsets.get(field).copied().flatten().ok_or("not a 4 byte field")?;
        row.get_mut(at..at + 4).ok_or("no such field")?.copy_from_slice(&value.to_le_bytes());
    }
    Ok(out)
}

/// The language file with `text` added under a new id, one above the highest.
pub fn append_text(bin: &[u8], text: &str) -> Result<(Vec<u8>, u32), String> {
    if bin.get(..4) != Some(b"XETL") {
        return Err("not a language file".into());
    }
    let (count, records) = (long(bin, 64)?, HEADER + long(bin, 72)?);
    let (chars, strings) = (long(bin, 80)?, HEADER + long(bin, 88)?);
    let table = bin.get(records..records + count * 8).ok_or("language records are truncated")?;
    let old = bin.get(strings..strings + chars * 2).ok_or("language texts are truncated")?;
    let last = table.rchunks(8).next().ok_or("empty language file")?;
    let id = u32::from_le_bytes(last[..4].try_into().unwrap()) + 1;
    let units: Vec<u16> = text.encode_utf16().chain([0]).collect();

    let mut out = bin.get(..records).ok_or("language header is truncated")?.to_vec();
    out.extend_from_slice(table);
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&u32::try_from(chars).map_err(|_| "too many texts")?.to_le_bytes());
    out.resize(align16(out.len()), 0);
    let strings = out.len();
    out.extend_from_slice(old);
    units.iter().for_each(|u| out.extend_from_slice(&u.to_le_bytes()));
    out.resize(align16(out.len()), 0);
    put_long(&mut out, 64, count + 1);
    put_long(&mut out, 80, chars + units.len());
    put_long(&mut out, 88, strings - HEADER);
    Ok((out, id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(b: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
    }

    /// Two fields, one row with id 2.
    fn small_table() -> Vec<u8> {
        let mut b = vec![0; HEADER];
        b[..4].copy_from_slice(b"LBTD");
        for (at, v) in [(24, 8), (32, 2), (48, 1), (56, 8), (64, 0), (72, 3), (80, 16)] {
            put_long(&mut b, at, v);
        }
        b.extend([2, 77].iter().flat_map(|v: &u32| v.to_le_bytes()));
        b.resize(HEADER + 16, 0);
        b.extend([-1, -1, 0].iter().flat_map(|v: &i32| v.to_le_bytes()));
        b.resize(align16(b.len()), 0);
        b
    }

    #[test]
    fn a_field_behind_a_text_is_found() {
        // Number, text, number: they start at 0, 8 and 16.
        let mut b = vec![0; HEADER];
        b[..4].copy_from_slice(b"LBTD");
        for (at, v) in [(24, 24), (32, 3), (40, 0), (48, 1), (56, 24), (64, 80), (72, 1), (80, 112)] {
            put_long(&mut b, at, v);
        }
        for kind in [3u16, 130, 3] {
            let mut field = [0u8; 24];
            field[16..18].copy_from_slice(&kind.to_le_bytes());
            b.extend(field);
        }
        b.resize(HEADER + 80 + 32, 0);
        b.extend(0i32.to_le_bytes());
        let out = set_row(&b, 0, &[(2, 7)]).unwrap();
        assert_eq!(word(&out, HEADER + 80 + 16), 7);
        assert!(set_row(&b, 0, &[(1, 7)]).is_err());
    }

    #[test]
    fn a_field_of_one_row_changes() {
        let table = small_table();
        let out = set_row(&table, 2, &[(1, 9)]).unwrap();
        assert_eq!([word(&out, HEADER), word(&out, HEADER + 4)], [2, 9]);
        assert_eq!(out.len(), table.len());
        assert!(set_row(&table, 1, &[(1, 9)]).is_err());
        assert!(set_row(&table, 2, &[(0, 9)]).is_err());
    }

    #[test]
    fn a_row_is_appended_with_the_next_id() {
        let (out, id) = append_row(&small_table(), 2, &[(1, 5)]).unwrap();
        assert_eq!(id, 3);
        assert_eq!([word(&out, HEADER + 8), word(&out, HEADER + 12)], [3, 5]);
        let lookup = HEADER + long(&out, 80).unwrap();
        assert_eq!(word(&out, lookup + 12), 1);
        // The result can be extended again.
        assert_eq!(append_row(&out, 3, &[]).unwrap().1, 4);
        assert!(append_row(&out, 1, &[]).is_err());
    }
}
