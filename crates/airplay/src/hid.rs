//! USB HID report descriptors and touch reports.

use std::collections::{BTreeMap, HashMap};

use crate::{Error, Result};

/// Upper bound on the input fields one descriptor may declare, so that a
/// hostile report count cannot exhaust memory.
pub const MAX_INPUT_FIELDS: usize = 65536;

const PAGE_DESKTOP: u32 = 0x01;
const PAGE_DIGITIZER: u32 = 0x0d;
const USAGE_X: u32 = 0x30;
const USAGE_Y: u32 = 0x31;
const USAGE_TIP_SWITCH: u32 = 0x42;
const USAGE_TOUCH: u32 = 0x33;

/// Where one input value sits in a report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HidField {
    /// 0 when the descriptor declares no report ids.
    pub report_id: u32,
    pub usage_page: u32,
    pub usage: u32,
    /// Counted from the first byte after the report id byte.
    pub bit_offset: u64,
    pub bit_size: u32,
    pub logical_min: i64,
    pub logical_max: i64,
    pub relative: bool,
    /// Index of the innermost open collection, `None` outside any.
    pub collection: Option<usize>,
}

#[derive(Debug, Clone, Copy, Default)]
struct Globals {
    usage_page: u32,
    logical_min: i64,
    /// Raw data and its size in bytes; resolved against the minimum when an
    /// input item uses it.
    logical_max: (u32, usize),
    report_size: u32,
    report_id: u32,
    report_count: u32,
}

impl Globals {
    fn resolved_max(&self) -> i64 {
        let (raw, size) = self.logical_max;
        let signed = sign_extend(raw, size);
        if signed < self.logical_min {
            i64::from(raw)
        } else {
            signed
        }
    }
}

/// A usage with its page.
type Usage = (u32, u32);

#[derive(Debug, Default)]
struct Locals {
    usages: Vec<Usage>,
    minimum: Option<Usage>,
    maximum: Option<Usage>,
}

impl Locals {
    fn range_len(&self) -> u64 {
        match (self.minimum, self.maximum) {
            (Some((_, lo)), Some((_, hi))) if hi >= lo => u64::from(hi - lo) + 1,
            _ => 0,
        }
    }

    fn usage(&self, k: u64, current_page: u32) -> Usage {
        let listed = self.usages.len() as u64;
        let range = self.range_len();
        if listed + range == 0 {
            return (current_page, 0);
        }
        let index = k.min(listed + range - 1);
        if index < listed {
            self.usages[index as usize]
        } else {
            let (page, lo) = self.minimum.unwrap_or_default();
            // index - listed < range <= 2^32, and lo + that <= hi.
            (page, lo + (index - listed) as u32)
        }
    }
}

fn sign_extend(raw: u32, size: usize) -> i64 {
    match size {
        0 => 0,
        1 => i64::from(raw as u8 as i8),
        2 => i64::from(raw as u16 as i16),
        _ => i64::from(raw as i32),
    }
}

/// Parses a report descriptor and returns its input fields, in order.
pub fn hid_input_fields(descriptor: &[u8]) -> Result<Vec<HidField>> {
    let mut fields = Vec::new();
    let mut globals = Globals::default();
    let mut stack: Vec<Globals> = Vec::new();
    let mut locals = Locals::default();
    let mut collections: Vec<usize> = Vec::new();
    let mut next_collection = 0usize;
    let mut offsets: HashMap<u32, u64> = HashMap::new();

    let mut rest = descriptor;
    while let Some((&prefix, tail)) = rest.split_first() {
        if prefix == 0xfe {
            let (&[size, _tag], tail) = tail
                .split_first_chunk::<2>()
                .ok_or(Error::Truncated("HID long item"))?;
            rest = tail
                .get(usize::from(size)..)
                .ok_or(Error::Truncated("HID long item"))?;
            continue;
        }
        let size = [0, 1, 2, 4][usize::from(prefix & 0x03)];
        if tail.len() < size {
            return Err(Error::Truncated("HID item"));
        }
        let (data, tail) = tail.split_at(size);
        rest = tail;
        let raw = data
            .iter()
            .rev()
            .fold(0u32, |acc, &b| (acc << 8) | u32::from(b));
        let tag = prefix >> 4;

        match (prefix >> 2) & 0x03 {
            0 => {
                match tag {
                    8 => {
                        let advance =
                            u64::from(globals.report_count) * u64::from(globals.report_size);
                        let offset = offsets.entry(globals.report_id).or_insert(0);
                        let start = *offset;
                        *offset = start
                            .checked_add(advance)
                            .ok_or(Error::OutOfRange("bit offset"))?;
                        let constant = raw & 0x01 != 0;
                        let array = raw & 0x02 == 0;
                        if !constant && !array {
                            let count = globals.report_count as usize;
                            if fields.len().saturating_add(count) > MAX_INPUT_FIELDS {
                                return Err(Error::TooManyFields);
                            }
                            let logical_max = globals.resolved_max();
                            for k in 0..u64::from(globals.report_count) {
                                let (usage_page, usage) = locals.usage(k, globals.usage_page);
                                fields.push(HidField {
                                    report_id: globals.report_id,
                                    usage_page,
                                    usage,
                                    bit_offset: start + k * u64::from(globals.report_size),
                                    bit_size: globals.report_size,
                                    logical_min: globals.logical_min,
                                    logical_max,
                                    relative: raw & 0x04 != 0,
                                    collection: collections.last().copied(),
                                });
                            }
                        }
                    }
                    10 => {
                        collections.push(next_collection);
                        next_collection += 1;
                    }
                    12 => {
                        collections.pop().ok_or(Error::UnbalancedCollection)?;
                    }
                    _ => {}
                }
                locals = Locals::default();
            }
            1 => match tag {
                0 => globals.usage_page = raw,
                1 => globals.logical_min = sign_extend(raw, size),
                2 => globals.logical_max = (raw, size),
                7 => globals.report_size = raw,
                8 => globals.report_id = raw,
                9 => globals.report_count = raw,
                10 => stack.push(globals),
                11 => globals = stack.pop().ok_or(Error::PopWithoutPush)?,
                _ => {}
            },
            2 => {
                let usage = if size == 4 {
                    (raw >> 16, raw & 0xffff)
                } else {
                    (globals.usage_page, raw)
                };
                match tag {
                    0 => locals.usages.push(usage),
                    1 => locals.minimum = Some(usage),
                    2 => locals.maximum = Some(usage),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    Ok(fields)
}

/// Reads one field from a report. Returns `None` when the field has a
/// report id and the report's first byte is a different one.
pub fn hid_read(report: &[u8], field: &HidField) -> Result<Option<i64>> {
    if !(1..=32).contains(&field.bit_size) {
        return Err(Error::OutOfRange("bit_size"));
    }
    let body = if field.report_id != 0 {
        let (&id, body) = report.split_first().ok_or(Error::ReportTooShort)?;
        if u32::from(id) != field.report_id {
            return Ok(None);
        }
        body
    } else {
        report
    };
    let first = usize::try_from(field.bit_offset / 8).map_err(|_| Error::ReportTooShort)?;
    let shift = (field.bit_offset % 8) as u32;
    let len = (shift + field.bit_size).div_ceil(8) as usize;
    let bytes = first
        .checked_add(len)
        .and_then(|end| body.get(first..end))
        .ok_or(Error::ReportTooShort)?;
    let wide = bytes
        .iter()
        .rev()
        .fold(0u64, |acc, &b| (acc << 8) | u64::from(b));
    let value = (wide >> shift) & ((1u64 << field.bit_size) - 1);
    let negative = field.logical_min < 0 && value >> (field.bit_size - 1) & 1 == 1;
    Ok(Some(if negative {
        value as i64 - (1i64 << field.bit_size)
    } else {
        value as i64
    }))
}

/// One touch contact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Touch {
    pub tip: bool,
    pub x: i64,
    pub y: i64,
    pub x_min: i64,
    pub x_max: i64,
    pub y_min: i64,
    pub y_max: i64,
}

/// One contact per collection with both an X and a Y field, in collection
/// order. Contacts for another report id are left out.
pub fn hid_touches(descriptor: &[u8], report: &[u8]) -> Result<Vec<Touch>> {
    let fields = hid_input_fields(descriptor)?;
    let mut groups: BTreeMap<Option<usize>, Vec<&HidField>> = BTreeMap::new();
    for field in &fields {
        groups.entry(field.collection).or_default().push(field);
    }

    let mut touches = Vec::new();
    for group in groups.values() {
        let find = |page: u32, usage: u32| {
            group
                .iter()
                .find(|f| f.usage_page == page && f.usage == usage)
        };
        let (Some(x_field), Some(y_field)) =
            (find(PAGE_DESKTOP, USAGE_X), find(PAGE_DESKTOP, USAGE_Y))
        else {
            continue;
        };
        let (Some(x), Some(y)) = (hid_read(report, x_field)?, hid_read(report, y_field)?) else {
            continue;
        };
        let tip_fields: Vec<_> = group
            .iter()
            .filter(|f| {
                f.usage_page == PAGE_DIGITIZER
                    && (f.usage == USAGE_TIP_SWITCH || f.usage == USAGE_TOUCH)
            })
            .collect();
        let mut tip = tip_fields.is_empty();
        for field in tip_fields {
            if hid_read(report, field)?.is_some_and(|v| v != 0) {
                tip = true;
            }
        }
        touches.push(Touch {
            tip,
            x,
            y,
            x_min: x_field.logical_min,
            x_max: x_field.logical_max,
            y_min: y_field.logical_min,
            y_max: y_field.logical_max,
        });
    }
    Ok(touches)
}
