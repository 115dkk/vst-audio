#![deny(unsafe_code)]

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    mem::{offset_of, size_of},
    path::Path,
};
use vst_audio_ffi::*;

#[derive(Clone, Copy, Debug)]
struct FieldSpec {
    name: &'static str,
    c_type: &'static str,
}

#[derive(Clone, Copy, Debug)]
struct StructSpec {
    name: &'static str,
    fields: &'static [FieldSpec],
}

const STRUCTS: &[StructSpec] = &[
    StructSpec {
        name: "VstaUtf8",
        fields: &[
            FieldSpec {
                name: "data",
                c_type: "const uint8_t *",
            },
            FieldSpec {
                name: "len",
                c_type: "size_t",
            },
        ],
    },
    StructSpec {
        name: "VstaEnvPair",
        fields: &[
            FieldSpec {
                name: "key",
                c_type: "const uint8_t *",
            },
            FieldSpec {
                name: "key_len",
                c_type: "size_t",
            },
            FieldSpec {
                name: "value",
                c_type: "const uint8_t *",
            },
            FieldSpec {
                name: "value_len",
                c_type: "size_t",
            },
        ],
    },
    StructSpec {
        name: "VstaClassInfo",
        fields: &[
            FieldSpec {
                name: "id",
                c_type: "uint8_t[16]",
            },
            FieldSpec {
                name: "name",
                c_type: "const uint8_t *",
            },
            FieldSpec {
                name: "name_len",
                c_type: "size_t",
            },
            FieldSpec {
                name: "vendor",
                c_type: "const uint8_t *",
            },
            FieldSpec {
                name: "vendor_len",
                c_type: "size_t",
            },
            FieldSpec {
                name: "category",
                c_type: "const uint8_t *",
            },
            FieldSpec {
                name: "category_len",
                c_type: "size_t",
            },
        ],
    },
    StructSpec {
        name: "VstaPluginInfo",
        fields: &[
            FieldSpec {
                name: "input_channels",
                c_type: "uint32_t",
            },
            FieldSpec {
                name: "output_channels",
                c_type: "uint32_t",
            },
            FieldSpec {
                name: "sample_rate",
                c_type: "uint32_t",
            },
            FieldSpec {
                name: "block_size",
                c_type: "uint32_t",
            },
            FieldSpec {
                name: "sample_format",
                c_type: "int32_t",
            },
            FieldSpec {
                name: "latency",
                c_type: "uint32_t",
            },
        ],
    },
    StructSpec {
        name: "VstaBlocksInfo",
        fields: &[
            FieldSpec {
                name: "input_channels",
                c_type: "uint32_t",
            },
            FieldSpec {
                name: "output_channels",
                c_type: "uint32_t",
            },
            FieldSpec {
                name: "quantum",
                c_type: "uint32_t",
            },
            FieldSpec {
                name: "depth",
                c_type: "uint32_t",
            },
            FieldSpec {
                name: "sample_format",
                c_type: "int32_t",
            },
            FieldSpec {
                name: "plugin_latency",
                c_type: "uint32_t",
            },
            FieldSpec {
                name: "total_latency",
                c_type: "size_t",
            },
        ],
    },
    StructSpec {
        name: "VstaParameter",
        fields: &[
            FieldSpec {
                name: "id",
                c_type: "uint32_t",
            },
            FieldSpec {
                name: "name",
                c_type: "const uint8_t *",
            },
            FieldSpec {
                name: "name_len",
                c_type: "size_t",
            },
            FieldSpec {
                name: "unit",
                c_type: "const uint8_t *",
            },
            FieldSpec {
                name: "unit_len",
                c_type: "size_t",
            },
            FieldSpec {
                name: "value",
                c_type: "double",
            },
            FieldSpec {
                name: "default_value",
                c_type: "double",
            },
            FieldSpec {
                name: "has_default",
                c_type: "uint8_t",
            },
            FieldSpec {
                name: "steps",
                c_type: "uint32_t",
            },
            FieldSpec {
                name: "has_steps",
                c_type: "uint8_t",
            },
            FieldSpec {
                name: "automatable",
                c_type: "uint8_t",
            },
            FieldSpec {
                name: "read_only",
                c_type: "uint8_t",
            },
            FieldSpec {
                name: "hidden",
                c_type: "uint8_t",
            },
        ],
    },
];

fn manifest_dir() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn read_header() -> String {
    fs::read_to_string(manifest_dir().join("include/vst_audio.h"))
        .expect("read include/vst_audio.h")
}

fn read_rust_sources() -> String {
    ["src/lib.rs", "src/core.rs"]
        .into_iter()
        .map(|path| {
            fs::read_to_string(manifest_dir().join(path))
                .unwrap_or_else(|error| panic!("read {path}: {error}"))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn strip_c_comments(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index..].starts_with(b"/*") {
            let start = index;
            index += 2;
            while index + 1 < bytes.len() && !bytes[index..].starts_with(b"*/") {
                if bytes[index] == b'\n' {
                    output.push(b'\n');
                }
                index += 1;
            }
            assert!(
                index + 1 < bytes.len(),
                "unterminated C comment at byte {start}"
            );
            index += 2;
        } else if bytes[index..].starts_with(b"//") {
            index += 2;
            while index < bytes.len() && bytes[index] != b'\n' {
                index += 1;
            }
        } else {
            output.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(output).expect("header contains only valid UTF-8")
}

fn identifier_at(text: &str, start: usize) -> &str {
    let bytes = text.as_bytes();
    let end = bytes[start..]
        .iter()
        .position(|byte| !(byte.is_ascii_alphanumeric() || *byte == b'_'))
        .map_or(bytes.len(), |length| start + length);
    &text[start..end]
}

fn parse_header_functions(header: &str) -> BTreeSet<String> {
    let header = strip_c_comments(header);
    let mut functions = BTreeSet::new();
    for declaration in header.split(';') {
        let mut offset = 0;
        while let Some(relative) = declaration[offset..].find("vsta_") {
            let start = offset + relative;
            let name = identifier_at(declaration, start);
            let rest = declaration[start + name.len()..].trim_start();
            assert!(
                rest.starts_with('('),
                "could not parse header function near {name:?}: {declaration:?}"
            );
            assert!(
                functions.insert(name.to_owned()),
                "duplicate header declaration for {name}"
            );
            offset = start + name.len();
        }
    }
    assert!(
        !functions.is_empty(),
        "parsed no vsta_* header declarations"
    );
    functions
}

fn parse_rust_exports(source: &str) -> BTreeSet<String> {
    const MARKER: &str = "#[unsafe(no_mangle)]";
    const FUNCTION: &str = "extern \"C\" fn";

    let mut exports = BTreeSet::new();
    let mut rest = source;
    let mut marker_count = 0;
    while let Some(marker) = rest.find(MARKER) {
        marker_count += 1;
        let after_marker = &rest[marker + MARKER.len()..];
        let end = after_marker.find(MARKER).unwrap_or(after_marker.len());
        let item = &after_marker[..end];
        let function = item.find(FUNCTION).unwrap_or_else(|| {
            panic!("{MARKER} is not followed by an extern C function: {item:?}")
        });
        let after_function = item[function + FUNCTION.len()..].trim_start();
        let name = identifier_at(after_function, 0);
        assert!(
            name.starts_with("vsta_") && !name.is_empty(),
            "could not parse exported function name from {item:?}"
        );
        assert!(
            exports.insert(name.to_owned()),
            "duplicate Rust export {name}"
        );
        rest = after_marker;
    }
    assert!(marker_count > 0, "found no #[unsafe(no_mangle)] exports");
    assert!(!exports.is_empty(), "parsed no Rust vsta_* exports");
    exports
}

fn parse_integer(token: &str) -> i64 {
    let token = token.trim();
    let token = token.trim_end_matches(['u', 'U', 'l', 'L']);
    token
        .parse()
        .unwrap_or_else(|error| panic!("invalid integer constant {token:?}: {error}"))
}

fn parse_header_constants(header: &str) -> BTreeMap<String, i64> {
    let mut constants = BTreeMap::new();
    for line in strip_c_comments(header).lines() {
        let mut words = line.split_whitespace();
        if words.next() != Some("#define") {
            continue;
        }
        let Some(name) = words.next() else {
            continue;
        };
        if !name.starts_with("VSTA_") {
            continue;
        }
        let value = words
            .next()
            .unwrap_or_else(|| panic!("missing value for header constant {name}"));
        assert!(
            words.next().is_none(),
            "unexpected tokens after header constant {name}"
        );
        assert!(
            constants
                .insert(name.to_owned(), parse_integer(value))
                .is_none(),
            "duplicate header constant {name}"
        );
    }
    assert!(!constants.is_empty(), "parsed no VSTA_* header constants");
    constants
}

fn expected_fields(spec: StructSpec) -> Vec<(String, String)> {
    spec.fields
        .iter()
        .map(|field| (field.name.to_owned(), field.c_type.to_owned()))
        .collect()
}

fn parse_c_field(declaration: &str, struct_name: &str) -> (String, String) {
    let declaration = declaration.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        !declaration.is_empty(),
        "empty field declaration in {struct_name}"
    );

    if let Some(name) = declaration.strip_prefix("const uint8_t *") {
        assert!(
            !name.is_empty()
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_'),
            "invalid pointer field in {struct_name}: {declaration:?}"
        );
        return (name.to_owned(), "const uint8_t *".to_owned());
    }

    let mut words = declaration.split_whitespace();
    let c_type = words
        .next()
        .unwrap_or_else(|| panic!("missing C type in {struct_name}: {declaration:?}"));
    let declarator = words
        .next()
        .unwrap_or_else(|| panic!("missing field name in {struct_name}: {declaration:?}"));
    assert!(
        words.next().is_none(),
        "unsupported C field in {struct_name}: {declaration:?}"
    );
    if let Some(bracket) = declarator.find('[') {
        let name = &declarator[..bracket];
        let array = &declarator[bracket..];
        assert!(
            array.ends_with(']') && c_type == "uint8_t",
            "unsupported C array field in {struct_name}: {declaration:?}"
        );
        return (name.to_owned(), format!("{c_type}{array}"));
    }
    (declarator.to_owned(), c_type.to_owned())
}

fn parse_header_struct(header: &str, spec: StructSpec) -> Vec<(String, String)> {
    let marker = format!("typedef struct {} {{", spec.name);
    let header = strip_c_comments(header);
    let start = header
        .find(&marker)
        .unwrap_or_else(|| panic!("header is missing definition for {}", spec.name));
    assert!(
        header[start + marker.len()..].find(&marker).is_none(),
        "header defines {} more than once",
        spec.name
    );
    let body_start = start + marker.len();
    let body_end = header[body_start..]
        .find('}')
        .map(|length| body_start + length)
        .unwrap_or_else(|| panic!("unterminated header definition for {}", spec.name));
    let fields = header[body_start..body_end]
        .split(';')
        .filter(|field| !field.trim().is_empty())
        .map(|field| parse_c_field(field, spec.name))
        .collect::<Vec<_>>();
    assert!(
        !fields.is_empty(),
        "parsed no fields from header struct {}",
        spec.name
    );
    fields
}

fn rust_type_to_c(rust_type: &str) -> String {
    let rust_type = rust_type.split_whitespace().collect::<Vec<_>>().join(" ");
    match rust_type.as_str() {
        "u8" => "uint8_t".to_owned(),
        "u32" => "uint32_t".to_owned(),
        "i32" => "int32_t".to_owned(),
        "f64" => "double".to_owned(),
        "usize" => "size_t".to_owned(),
        "*const u8" => "const uint8_t *".to_owned(),
        "[u8; 16]" => "uint8_t[16]".to_owned(),
        _ => format!("unsupported Rust type {rust_type}"),
    }
}

fn parse_rust_field(field: &str, struct_name: &str) -> (String, String) {
    let field = field.trim();
    let field = field
        .strip_prefix("pub ")
        .unwrap_or_else(|| panic!("non-public field in repr(C) struct {struct_name}: {field:?}"));
    let (name, rust_type) = field
        .split_once(':')
        .unwrap_or_else(|| panic!("invalid Rust field in {struct_name}: {field:?}"));
    (name.trim().to_owned(), rust_type_to_c(rust_type.trim()))
}

fn parse_rust_structs(source: &str) -> BTreeMap<String, Vec<(String, String)>> {
    const MARKER: &str = "#[repr(C)]";
    const STRUCT: &str = "pub struct ";

    let mut structs = BTreeMap::new();
    let mut rest = source;
    let mut marker_count = 0;
    while let Some(marker) = rest.find(MARKER) {
        marker_count += 1;
        let after_marker = &rest[marker + MARKER.len()..];
        let end = after_marker.find(MARKER).unwrap_or(after_marker.len());
        let item = &after_marker[..end];
        let struct_start = item
            .find(STRUCT)
            .unwrap_or_else(|| panic!("{MARKER} is not followed by a public struct: {item:?}"));
        let after_struct = &item[struct_start + STRUCT.len()..];
        let name = identifier_at(after_struct, 0);
        assert!(!name.is_empty(), "could not parse repr(C) struct name");
        let body_start = after_struct
            .find('{')
            .unwrap_or_else(|| panic!("missing body for repr(C) struct {name}"));
        let body_end = after_struct[body_start + 1..]
            .find('}')
            .map(|length| body_start + 1 + length)
            .unwrap_or_else(|| panic!("unterminated repr(C) struct {name}"));
        let fields = after_struct[body_start + 1..body_end]
            .split(',')
            .filter(|field| !field.trim().is_empty())
            .map(|field| parse_rust_field(field, name))
            .collect::<Vec<_>>();
        assert!(
            !fields.is_empty(),
            "parsed no fields from Rust struct {name}"
        );
        assert!(
            structs.insert(name.to_owned(), fields).is_none(),
            "duplicate Rust repr(C) struct {name}"
        );
        rest = after_marker;
    }
    assert!(marker_count > 0, "found no #[repr(C)] structs");
    assert!(!structs.is_empty(), "parsed no Rust repr(C) structs");
    structs
}

fn c_size_and_alignment(c_type: &str) -> (usize, usize) {
    match c_type {
        "uint8_t" => (1, 1),
        "uint32_t" | "int32_t" => (4, 4),
        "double" => (8, 8),
        "size_t" | "const uint8_t *" => (size_of::<usize>(), size_of::<usize>()),
        "uint8_t[16]" => (16, 1),
        _ => panic!("no C layout rule for {c_type}"),
    }
}

fn align_up(value: usize, alignment: usize) -> usize {
    value.div_ceil(alignment) * alignment
}

fn check_layout<T>(name: &str, rust_offsets: &[usize]) {
    let spec = STRUCTS
        .iter()
        .copied()
        .find(|spec| spec.name == name)
        .unwrap_or_else(|| panic!("missing explicit struct table entry for {name}"));
    assert_eq!(
        rust_offsets.len(),
        spec.fields.len(),
        "offset table does not name every field of {name}"
    );

    let mut c_offsets = Vec::with_capacity(spec.fields.len());
    let mut c_size = 0;
    let mut c_alignment = 1;
    for field in spec.fields {
        let (size, alignment) = c_size_and_alignment(field.c_type);
        c_size = align_up(c_size, alignment);
        c_offsets.push(c_size);
        c_size += size;
        c_alignment = c_alignment.max(alignment);
    }
    c_size = align_up(c_size, c_alignment);

    assert_eq!(
        rust_offsets, c_offsets,
        "Rust field offsets for {name} differ from the C natural-alignment layout"
    );
    assert_eq!(
        size_of::<T>(),
        c_size,
        "Rust size for {name} differs from the C natural-alignment size"
    );
}

#[test]
fn header_function_set_matches_rust_exports() {
    let header = parse_header_functions(&read_header());
    let rust = parse_rust_exports(&read_rust_sources());
    let missing_from_header = rust.difference(&header).cloned().collect::<Vec<_>>();
    let missing_from_rust = header.difference(&rust).cloned().collect::<Vec<_>>();
    assert!(
        missing_from_header.is_empty() && missing_from_rust.is_empty(),
        "C ABI function declarations drifted\nmissing from header: {missing_from_header:?}\nmissing from Rust exports: {missing_from_rust:?}"
    );
}

#[test]
fn header_abi_version_matches_rust() {
    let constants = parse_header_constants(&read_header());
    let header = constants
        .get("VSTA_ABI_VERSION")
        .copied()
        .expect("header is missing VSTA_ABI_VERSION");
    let rust = i64::from(vsta_abi_version());
    assert_eq!(
        header, rust,
        "ABI version drift: header VSTA_ABI_VERSION={header}, Rust vsta_abi_version()={rust}"
    );
}

#[test]
fn header_named_constants_match_rust() {
    let mut actual = parse_header_constants(&read_header());
    actual.remove("VSTA_ABI_VERSION");
    let expected = BTreeMap::from([
        ("VSTA_OK".to_owned(), i64::from(VSTA_OK)),
        (
            "VSTA_INVALID_ARGUMENT".to_owned(),
            i64::from(VSTA_INVALID_ARGUMENT),
        ),
        ("VSTA_START".to_owned(), i64::from(VSTA_START)),
        ("VSTA_RENDER".to_owned(), i64::from(VSTA_RENDER)),
        (
            "VSTA_REQUEST_TIMEOUT".to_owned(),
            i64::from(VSTA_REQUEST_TIMEOUT),
        ),
        ("VSTA_FAILED".to_owned(), i64::from(VSTA_FAILED)),
        ("VSTA_PANIC".to_owned(), i64::from(VSTA_PANIC)),
        (
            "VSTA_BLOCK_DELIVERED".to_owned(),
            i64::from(VSTA_BLOCK_DELIVERED),
        ),
        ("VSTA_BLOCK_MISSED".to_owned(), i64::from(VSTA_BLOCK_MISSED)),
        (
            "VSTA_BLOCK_INVALID_BUFFER".to_owned(),
            i64::from(VSTA_BLOCK_INVALID_BUFFER),
        ),
        (
            "VSTA_PLUGIN_FORMAT_AUTO".to_owned(),
            i64::from(VSTA_PLUGIN_FORMAT_AUTO),
        ),
        (
            "VSTA_PLUGIN_FORMAT_VST2".to_owned(),
            i64::from(VSTA_PLUGIN_FORMAT_VST2),
        ),
        (
            "VSTA_PLUGIN_FORMAT_VST3".to_owned(),
            i64::from(VSTA_PLUGIN_FORMAT_VST3),
        ),
        (
            "VSTA_SAMPLE_FORMAT_F32".to_owned(),
            i64::from(VSTA_SAMPLE_FORMAT_F32),
        ),
        (
            "VSTA_SAMPLE_FORMAT_F64".to_owned(),
            i64::from(VSTA_SAMPLE_FORMAT_F64),
        ),
        (
            "VSTA_RUNTIME_NATIVE".to_owned(),
            i64::from(VSTA_RUNTIME_NATIVE),
        ),
        (
            "VSTA_RUNTIME_LINUX_GLIBC".to_owned(),
            i64::from(VSTA_RUNTIME_LINUX_GLIBC),
        ),
        (
            "VSTA_RUNTIME_WINDOWS".to_owned(),
            i64::from(VSTA_RUNTIME_WINDOWS),
        ),
        (
            "VSTA_ARCHITECTURE_X86".to_owned(),
            i64::from(VSTA_ARCHITECTURE_X86),
        ),
        (
            "VSTA_ARCHITECTURE_X86_64".to_owned(),
            i64::from(VSTA_ARCHITECTURE_X86_64),
        ),
        (
            "VSTA_ARCHITECTURE_AARCH64".to_owned(),
            i64::from(VSTA_ARCHITECTURE_AARCH64),
        ),
    ]);
    assert_eq!(
        actual, expected,
        "named C ABI constants differ between the header and Rust"
    );
}

#[test]
fn repr_c_struct_declarations_match_explicit_table() {
    let header = read_header();
    let mut rust_structs = parse_rust_structs(&read_rust_sources());
    let expected_names = STRUCTS
        .iter()
        .map(|spec| spec.name.to_owned())
        .collect::<BTreeSet<_>>();
    let rust_names = rust_structs.keys().cloned().collect::<BTreeSet<_>>();
    assert_eq!(
        rust_names, expected_names,
        "Rust #[repr(C)] struct set differs from the explicit ABI table"
    );

    for spec in STRUCTS.iter().copied() {
        let expected = expected_fields(spec);
        let header_fields = parse_header_struct(&header, spec);
        assert_eq!(
            header_fields, expected,
            "header struct {} fields or C types drifted",
            spec.name
        );
        let rust_fields = rust_structs
            .remove(spec.name)
            .unwrap_or_else(|| panic!("Rust source is missing repr(C) struct {}", spec.name));
        assert_eq!(
            rust_fields, expected,
            "Rust struct {} fields or mapped C types drifted",
            spec.name
        );
    }
    assert!(
        rust_structs.is_empty(),
        "unchecked Rust repr(C) structs remain"
    );
}

#[test]
fn repr_c_struct_layouts_match_c_natural_alignment() {
    check_layout::<VstaUtf8>(
        "VstaUtf8",
        &[offset_of!(VstaUtf8, data), offset_of!(VstaUtf8, len)],
    );
    check_layout::<VstaEnvPair>(
        "VstaEnvPair",
        &[
            offset_of!(VstaEnvPair, key),
            offset_of!(VstaEnvPair, key_len),
            offset_of!(VstaEnvPair, value),
            offset_of!(VstaEnvPair, value_len),
        ],
    );
    check_layout::<VstaClassInfo>(
        "VstaClassInfo",
        &[
            offset_of!(VstaClassInfo, id),
            offset_of!(VstaClassInfo, name),
            offset_of!(VstaClassInfo, name_len),
            offset_of!(VstaClassInfo, vendor),
            offset_of!(VstaClassInfo, vendor_len),
            offset_of!(VstaClassInfo, category),
            offset_of!(VstaClassInfo, category_len),
        ],
    );
    check_layout::<VstaPluginInfo>(
        "VstaPluginInfo",
        &[
            offset_of!(VstaPluginInfo, input_channels),
            offset_of!(VstaPluginInfo, output_channels),
            offset_of!(VstaPluginInfo, sample_rate),
            offset_of!(VstaPluginInfo, block_size),
            offset_of!(VstaPluginInfo, sample_format),
            offset_of!(VstaPluginInfo, latency),
        ],
    );
    check_layout::<VstaBlocksInfo>(
        "VstaBlocksInfo",
        &[
            offset_of!(VstaBlocksInfo, input_channels),
            offset_of!(VstaBlocksInfo, output_channels),
            offset_of!(VstaBlocksInfo, quantum),
            offset_of!(VstaBlocksInfo, depth),
            offset_of!(VstaBlocksInfo, sample_format),
            offset_of!(VstaBlocksInfo, plugin_latency),
            offset_of!(VstaBlocksInfo, total_latency),
        ],
    );
    check_layout::<VstaParameter>(
        "VstaParameter",
        &[
            offset_of!(VstaParameter, id),
            offset_of!(VstaParameter, name),
            offset_of!(VstaParameter, name_len),
            offset_of!(VstaParameter, unit),
            offset_of!(VstaParameter, unit_len),
            offset_of!(VstaParameter, value),
            offset_of!(VstaParameter, default_value),
            offset_of!(VstaParameter, has_default),
            offset_of!(VstaParameter, steps),
            offset_of!(VstaParameter, has_steps),
            offset_of!(VstaParameter, automatable),
            offset_of!(VstaParameter, read_only),
            offset_of!(VstaParameter, hidden),
        ],
    );
}
