//! Q-03: proto check without `buf` (OQ-8 (b), CI-05). Lint rules L1..L7 and the breaking rules of
//! `docs/specs/WB-001-tasks.md` section 2.9, run on `wb_proto::FILE_DESCRIPTOR_SET` and on the
//! committed baseline `tests/baseline/workbench.node.v1.binpb`.
//!
//! Covers A-07 (lint of the live descriptor), A-12 (removing or renumbering a field breaks) and
//! A-13 (adding a field does not).
//!
//! Rewrite the baseline once, deliberately, after a reviewed change:
//! `WB_BLESS_PROTO_BASELINE=1 cargo test -p wb-proto --test proto_check`
//! Blessing refuses while the lint is not empty.
//!
//! The descriptor holds the `google/protobuf/*` imports. They are skipped by every rule: lint
//! and breaking rules apply to files of this repository only. A proto3 `optional` field creates
//! a synthetic oneof (`_name`); it is skipped by L4 and by the oneof-membership breaking rule.

use prost::Message;
use prost_types::field_descriptor_proto::{Label, Type};
use prost_types::{
    DescriptorProto, EnumDescriptorProto, FieldDescriptorProto, FileDescriptorProto,
    FileDescriptorSet, MethodDescriptorProto, ServiceDescriptorProto,
};
use std::collections::BTreeMap;
use std::sync::OnceLock;

const PACKAGE: &str = "workbench.node.v1";
const FILE_PREFIX: &str = "workbench/node/v1/";
const BASELINE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/baseline/workbench.node.v1.binpb"
);

// ---------------------------------------------------------------------------------------------
// Naming predicates
// ---------------------------------------------------------------------------------------------

fn is_pascal(s: &str) -> bool {
    s.chars().next().is_some_and(|c| c.is_ascii_uppercase())
        && s.chars().all(|c| c.is_ascii_alphanumeric())
}

fn snake_with(s: &str, ok: impl Fn(char) -> bool) -> bool {
    let first = s.chars().next();
    first.is_some_and(|c| c.is_ascii_alphabetic() && ok(c))
        && s.split('_')
            .all(|seg| !seg.is_empty() && seg.chars().all(|c| c.is_ascii_digit() || ok(c)))
}

fn is_lower_snake(s: &str) -> bool {
    snake_with(s, |c| c.is_ascii_lowercase())
}

fn is_upper_snake(s: &str) -> bool {
    snake_with(s, |c| c.is_ascii_uppercase())
}

/// `EventType` -> `EVENT_TYPE`.
fn upper_snake(pascal: &str) -> String {
    let mut out = String::new();
    let mut prev: Option<char> = None;
    for c in pascal.chars() {
        if c.is_ascii_uppercase()
            && prev.is_some_and(|p| p.is_ascii_lowercase() || p.is_ascii_digit())
        {
            out.push('_');
        }
        out.push(c.to_ascii_uppercase());
        prev = Some(c);
    }
    out
}

fn is_ours(f: &FileDescriptorProto) -> bool {
    !f.name().starts_with("google/")
}

// ---------------------------------------------------------------------------------------------
// Lint (2.9: L1..L7)
// ---------------------------------------------------------------------------------------------

/// Names of the oneofs that are real (not the synthetic `_field` oneof of a proto3 `optional`).
fn real_oneof<'a>(m: &'a DescriptorProto, f: &FieldDescriptorProto) -> Option<&'a str> {
    if f.proto3_optional() {
        return None;
    }
    f.oneof_index
        .and_then(|i| m.oneof_decl.get(usize::try_from(i).ok()?))
        .map(|o| o.name())
}

fn lint_enum(file: &str, scope: &str, e: &EnumDescriptorProto, out: &mut Vec<String>) {
    if !is_pascal(e.name()) {
        out.push(format!(
            "L3: {file}: enum {scope}{} is not PascalCase",
            e.name()
        ));
    }
    let prefix = upper_snake(e.name());
    for v in &e.value {
        let at = format!("{file}: enum {scope}{}.{}", e.name(), v.name());
        if !is_upper_snake(v.name()) {
            out.push(format!("L5: {at} is not UPPER_SNAKE_CASE"));
        }
        if !v.name().starts_with(&format!("{prefix}_")) {
            out.push(format!("L5: {at} lacks the prefix {prefix}_"));
        }
        if v.number() == 0 && v.name() != format!("{prefix}_UNSPECIFIED") {
            out.push(format!(
                "L5: {at} is value 0 and must be {prefix}_UNSPECIFIED"
            ));
        }
    }
    if !e.value.iter().any(|v| v.number() == 0) {
        out.push(format!(
            "L5: {file}: enum {scope}{} has no value 0",
            e.name()
        ));
    }
}

fn lint_message(file: &str, scope: &str, m: &DescriptorProto, out: &mut Vec<String>) {
    let here = format!("{scope}{}", m.name());
    if !is_pascal(m.name()) {
        out.push(format!("L3: {file}: message {here} is not PascalCase"));
    }
    for f in &m.field {
        if !is_lower_snake(f.name()) {
            out.push(format!(
                "L4: {file}: field {here}.{} is not lower_snake_case",
                f.name()
            ));
        }
        if f.label() == Label::Required {
            out.push(format!("L6: {file}: field {here}.{} is required", f.name()));
        }
        if (19000..20000).contains(&f.number()) {
            out.push(format!(
                "L6: {file}: field {here}.{} uses the reserved number {}",
                f.name(),
                f.number()
            ));
        }
    }
    let synthetic: Vec<i32> = m
        .field
        .iter()
        .filter(|f| f.proto3_optional())
        .filter_map(|f| f.oneof_index)
        .collect();
    for (i, o) in m.oneof_decl.iter().enumerate() {
        let is_synthetic = i32::try_from(i).is_ok_and(|i| synthetic.contains(&i));
        if !is_synthetic && !is_lower_snake(o.name()) {
            out.push(format!(
                "L4: {file}: oneof {here}.{} is not lower_snake_case",
                o.name()
            ));
        }
    }
    let nested = format!("{here}.");
    for n in &m.nested_type {
        lint_message(file, &nested, n, out);
    }
    for e in &m.enum_type {
        lint_enum(file, &nested, e, out);
    }
}

fn lint_service(file: &str, s: &ServiceDescriptorProto, out: &mut Vec<String>) {
    if !is_pascal(s.name()) {
        out.push(format!(
            "L3: {file}: service {} is not PascalCase",
            s.name()
        ));
    }
    for m in &s.method {
        if !is_pascal(m.name()) {
            out.push(format!(
                "L3: {file}: rpc {}.{} is not PascalCase",
                s.name(),
                m.name()
            ));
        }
        if matches!(m.name(), "Poll" | "Report") {
            out.push(format!(
                "L7: {file}: rpc {}.{} uses a reserved name",
                s.name(),
                m.name()
            ));
        }
    }
}

/// Lint rules L1 to L7. Returns one line per violation, each starting with the rule id.
fn lint(fds: &FileDescriptorSet) -> Vec<String> {
    let mut out = Vec::new();
    for f in fds.file.iter().filter(|f| is_ours(f)) {
        let name = f.name();
        if f.syntax() != "proto3" {
            out.push(format!(
                "L1: {name}: syntax is {:?}, not proto3",
                f.syntax()
            ));
        }
        if f.package() != PACKAGE {
            out.push(format!(
                "L2: {name}: package is {:?}, not {PACKAGE}",
                f.package()
            ));
        }
        let stem = name
            .strip_prefix(FILE_PREFIX)
            .and_then(|s| s.strip_suffix(".proto"));
        if !stem.is_some_and(is_lower_snake) {
            out.push(format!("L2: {name}: not {FILE_PREFIX}<lower_snake>.proto"));
        }
        for m in &f.message_type {
            lint_message(name, "", m, &mut out);
        }
        for e in &f.enum_type {
            lint_enum(name, "", e, &mut out);
        }
        for s in &f.service {
            lint_service(name, s, &mut out);
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Breaking check (2.9)
// ---------------------------------------------------------------------------------------------

#[derive(Default)]
struct Index<'a> {
    messages: BTreeMap<String, &'a DescriptorProto>,
    enums: BTreeMap<String, &'a EnumDescriptorProto>,
    services: BTreeMap<String, &'a ServiceDescriptorProto>,
}

impl<'a> Index<'a> {
    fn new(fds: &'a FileDescriptorSet) -> Self {
        let mut ix = Index::default();
        for f in fds.file.iter().filter(|f| is_ours(f)) {
            let pkg = f.package();
            for m in &f.message_type {
                ix.message(pkg, m);
            }
            for e in &f.enum_type {
                ix.enums.insert(format!("{pkg}.{}", e.name()), e);
            }
            for s in &f.service {
                ix.services.insert(format!("{pkg}.{}", s.name()), s);
            }
        }
        ix
    }

    fn message(&mut self, scope: &str, m: &'a DescriptorProto) {
        let fqn = format!("{scope}.{}", m.name());
        for n in &m.nested_type {
            self.message(&fqn, n);
        }
        for e in &m.enum_type {
            self.enums.insert(format!("{fqn}.{}", e.name()), e);
        }
        self.messages.insert(fqn, m);
    }
}

fn is_reserved(m: &DescriptorProto, number: i32) -> bool {
    // `end` is exclusive in a descriptor.
    m.reserved_range
        .iter()
        .any(|r| r.start() <= number && number < r.end())
}

fn breaking_field(
    msg: &str,
    bm: &DescriptorProto,
    bf: &FieldDescriptorProto,
    cm: &DescriptorProto,
    out: &mut Vec<String>,
) {
    let n = bf.number();
    let Some(cf) = cm.field.iter().find(|f| f.number() == n) else {
        if !is_reserved(cm, n) {
            out.push(format!(
                "{msg}: field {n} ({}) removed and its number is not reserved",
                bf.name()
            ));
        }
        return;
    };
    let at = format!("{msg}: field {n} ({})", bf.name());
    if bf.name() != cf.name() {
        out.push(format!("{at} renamed to {}", cf.name()));
    }
    if bf.r#type() != cf.r#type() {
        out.push(format!(
            "{at} type changed from {:?} to {:?}",
            bf.r#type(),
            cf.r#type()
        ));
    }
    // Empty for scalars.
    if bf.type_name() != cf.type_name() {
        out.push(format!(
            "{at} type name changed from {} to {}",
            bf.type_name(),
            cf.type_name()
        ));
    }
    if bf.label() != cf.label() {
        out.push(format!(
            "{at} label changed from {:?} to {:?}",
            bf.label(),
            cf.label()
        ));
    }
    let (bo, co) = (real_oneof(bm, bf), real_oneof(cm, cf));
    if bo != co {
        out.push(format!(
            "{at} oneof membership changed from {bo:?} to {co:?}"
        ));
    }
    // Explicit presence (proto3 `optional`) is part of the wire contract: a reader tells an
    // absent value from 0 (06 section 2.1). Both forms are LABEL_OPTIONAL and the synthetic
    // oneof is skipped above, so the flag is compared on its own (finding 14).
    if bf.proto3_optional() != cf.proto3_optional() {
        out.push(format!(
            "{at} presence changed (proto3 optional {} to {})",
            bf.proto3_optional(),
            cf.proto3_optional()
        ));
    }
}

fn breaking_enum(
    name: &str,
    be: &EnumDescriptorProto,
    ce: &EnumDescriptorProto,
    out: &mut Vec<String>,
) {
    for v in &be.value {
        if !ce.value.iter().any(|c| c.number() == v.number()) {
            out.push(format!(
                "enum {name}: value {} = {} disappeared",
                v.name(),
                v.number()
            ));
        }
        if let Some(c) = ce.value.iter().find(|c| c.name() == v.name())
            && c.number() != v.number()
        {
            out.push(format!(
                "enum {name}: value {} changed number from {} to {}",
                v.name(),
                v.number(),
                c.number()
            ));
        }
    }
}

fn breaking_rpc(
    svc: &str,
    b: &MethodDescriptorProto,
    c: &MethodDescriptorProto,
    out: &mut Vec<String>,
) {
    let at = format!("rpc {svc}.{}", b.name());
    if b.input_type() != c.input_type() {
        out.push(format!(
            "{at}: request type changed from {} to {}",
            b.input_type(),
            c.input_type()
        ));
    }
    if b.output_type() != c.output_type() {
        out.push(format!(
            "{at}: response type changed from {} to {}",
            b.output_type(),
            c.output_type()
        ));
    }
    if b.client_streaming() != c.client_streaming() || b.server_streaming() != c.server_streaming()
    {
        out.push(format!("{at}: streaming mode changed"));
    }
}

/// Breaking rules of 2.9, `baseline` against `current`. Empty means compatible.
fn breaking(baseline: &FileDescriptorSet, current: &FileDescriptorSet) -> Vec<String> {
    let (b, c) = (Index::new(baseline), Index::new(current));
    let mut out = Vec::new();
    for (name, bm) in &b.messages {
        let Some(cm) = c.messages.get(name) else {
            out.push(format!("message {name} removed"));
            continue;
        };
        for bf in &bm.field {
            breaking_field(name, bm, bf, cm, &mut out);
        }
    }
    for (name, be) in &b.enums {
        match c.enums.get(name) {
            Some(ce) => breaking_enum(name, be, ce, &mut out),
            None => out.push(format!("enum {name} removed")),
        }
    }
    for (name, bs) in &b.services {
        let Some(cs) = c.services.get(name) else {
            out.push(format!("service {name} removed"));
            continue;
        };
        for bm in &bs.method {
            match cs.method.iter().find(|m| m.name() == bm.name()) {
                Some(cm) => breaking_rpc(name, bm, cm, &mut out),
                None => out.push(format!("rpc {name}.{} removed", bm.name())),
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Inputs
// ---------------------------------------------------------------------------------------------

fn live() -> FileDescriptorSet {
    FileDescriptorSet::decode(wb_proto::FILE_DESCRIPTOR_SET).expect("live descriptor decodes")
}

/// The committed baseline. With `WB_BLESS_PROTO_BASELINE=1` it is rewritten from the live
/// descriptor first, once per test process, so concurrent tests never read a half-written file.
fn baseline() -> FileDescriptorSet {
    static BYTES: OnceLock<Vec<u8>> = OnceLock::new();
    let bytes = BYTES.get_or_init(|| {
        if std::env::var("WB_BLESS_PROTO_BASELINE").as_deref() == Ok("1") {
            let issues = lint(&live());
            assert!(
                issues.is_empty(),
                "refusing to bless, lint is not empty:\n{}",
                issues.join("\n")
            );
            std::fs::create_dir_all(std::path::Path::new(BASELINE).parent().unwrap()).unwrap();
            std::fs::write(BASELINE, wb_proto::FILE_DESCRIPTOR_SET).expect("write baseline");
        }
        std::fs::read(BASELINE).unwrap_or_else(|e| {
            panic!(
                "baseline {BASELINE} unreadable ({e}); create it with \
                 WB_BLESS_PROTO_BASELINE=1 cargo test -p wb-proto --test proto_check"
            )
        })
    });
    FileDescriptorSet::decode(bytes.as_slice()).expect("baseline decodes")
}

fn message_mut<'a>(fds: &'a mut FileDescriptorSet, name: &str) -> &'a mut DescriptorProto {
    fds.file
        .iter_mut()
        .filter(|f| f.package() == PACKAGE)
        .flat_map(|f| f.message_type.iter_mut())
        .find(|m| m.name() == name)
        .unwrap_or_else(|| panic!("message {name} not in the descriptor"))
}

fn enum_mut<'a>(fds: &'a mut FileDescriptorSet, name: &str) -> &'a mut EnumDescriptorProto {
    fds.file
        .iter_mut()
        .filter(|f| f.package() == PACKAGE)
        .flat_map(|f| f.enum_type.iter_mut())
        .find(|e| e.name() == name)
        .unwrap_or_else(|| panic!("enum {name} not in the descriptor"))
}

fn method_mut<'a>(fds: &'a mut FileDescriptorSet, name: &str) -> &'a mut MethodDescriptorProto {
    fds.file
        .iter_mut()
        .filter(|f| f.package() == PACKAGE)
        .flat_map(|f| f.service.iter_mut())
        .flat_map(|s| s.method.iter_mut())
        .find(|m| m.name() == name)
        .unwrap_or_else(|| panic!("rpc {name} not in the descriptor"))
}

fn field_mut<'a>(m: &'a mut DescriptorProto, name: &str) -> &'a mut FieldDescriptorProto {
    m.field
        .iter_mut()
        .find(|f| f.name() == name)
        .unwrap_or_else(|| panic!("field {name} not found"))
}

fn has(issues: &[String], needle: &str) -> bool {
    issues.iter().any(|i| i.contains(needle))
}

// ---------------------------------------------------------------------------------------------
// A-07: lint of the live descriptor
// ---------------------------------------------------------------------------------------------

#[test]
fn a07_lint_of_the_live_descriptor_is_empty() {
    let fds = live();
    // The skips of B-05 are exercised: google imports and synthetic oneofs are in the input.
    assert!(fds.file.iter().any(|f| f.name().starts_with("google/")));
    assert!(
        fds.file
            .iter()
            .filter(|f| is_ours(f))
            .flat_map(|f| &f.message_type)
            .any(|m| m.oneof_decl.iter().any(|o| o.name().starts_with('_')))
    );
    assert_eq!(lint(&fds), Vec::<String>::new());
}

#[test]
fn a07_lint_covers_the_five_files_of_the_package() {
    let fds = live();
    let mut names: Vec<&str> = fds
        .file
        .iter()
        .filter(|f| is_ours(f))
        .map(|f| f.name())
        .collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "workbench/node/v1/artifact.proto",
            "workbench/node/v1/command.proto",
            "workbench/node/v1/event.proto",
            "workbench/node/v1/gateway.proto",
            "workbench/node/v1/worker_ipc.proto",
        ]
    );
}

// Each rule must fire on a violation, or the empty result above proves nothing.

#[test]
fn a07_l1_proto2_is_reported() {
    let mut fds = live();
    fds.file.iter_mut().find(|f| is_ours(f)).unwrap().syntax = Some("proto2".into());
    assert!(has(&lint(&fds), "L1:"));
}

#[test]
fn a07_l2_package_and_file_name_are_reported() {
    let mut fds = live();
    fds.file.iter_mut().find(|f| is_ours(f)).unwrap().package = Some("workbench.node.v2".into());
    assert!(has(&lint(&fds), "L2:"));
    for bad in [
        "workbench/node/v1/BadName.proto",
        "workbench/node/v2/ok.proto",
        "other.proto",
        "workbench/node/v1/a-b.proto",
    ] {
        let mut fds = live();
        fds.file.iter_mut().find(|f| is_ours(f)).unwrap().name = Some(bad.into());
        assert!(has(&lint(&fds), "L2:"), "{bad}");
    }
}

#[test]
fn a07_l2_skips_google_imports_but_not_ours() {
    // A google/ file with a name and package that break L2 and L1 is ignored.
    let mut fds = live();
    let g = fds.file.iter_mut().find(|f| !is_ours(f)).unwrap();
    g.name = Some("google/protobuf/CamelCase.proto".into());
    g.syntax = Some("proto2".into());
    assert_eq!(lint(&fds), Vec::<String>::new());
}

#[test]
fn a07_l3_pascal_case_is_reported_for_message_enum_service_rpc() {
    let mut fds = live();
    message_mut(&mut fds, "Hello").name = Some("hello_msg".into());
    assert!(has(&lint(&fds), "L3:"));

    let mut fds = live();
    enum_mut(&mut fds, "StreamKind").name = Some("streamKind".into());
    assert!(has(&lint(&fds), "L3:"));

    let mut fds = live();
    fds.file
        .iter_mut()
        .flat_map(|f| f.service.iter_mut())
        .for_each(|s| s.name = Some("node_gateway".into()));
    assert!(has(&lint(&fds), "L3:"));

    let mut fds = live();
    method_mut(&mut fds, "Enroll").name = Some("enroll".into());
    assert!(has(&lint(&fds), "L3:"));
}

#[test]
fn a07_l4_snake_case_is_reported_for_field_and_oneof() {
    let mut fds = live();
    message_mut(&mut fds, "Hello").field[0].name = Some("BadField".into());
    assert!(has(&lint(&fds), "L4:"));

    let mut fds = live();
    message_mut(&mut fds, "WorkerIpc").oneof_decl[0].name = Some("BadOneof".into());
    assert!(has(&lint(&fds), "L4:"));
}

#[test]
fn a07_l4_skips_the_synthetic_oneof_of_proto3_optional() {
    // `_workspace_id` is not lower_snake_case by the L4 predicate, and is not reported.
    let fds = live();
    let m = fds
        .file
        .iter()
        .flat_map(|f| &f.message_type)
        .find(|m| m.name() == "PlatformEvent")
        .unwrap();
    assert!(m.oneof_decl.iter().any(|o| o.name() == "_workspace_id"));
    assert!(!is_lower_snake("_workspace_id"));
    assert!(!has(&lint(&fds), "L4:"));
}

#[test]
fn a07_l5_enum_value_rules_are_reported() {
    // Not UPPER_SNAKE.
    let mut fds = live();
    enum_mut(&mut fds, "StreamKind").value[1].name = Some("StreamKind_Node".into());
    assert!(has(&lint(&fds), "L5:"));

    // Missing prefix.
    let mut fds = live();
    enum_mut(&mut fds, "StreamKind").value[1].name = Some("NODE".into());
    assert!(has(&lint(&fds), "L5:"));

    // Value 0 is not <PREFIX>_UNSPECIFIED.
    let mut fds = live();
    enum_mut(&mut fds, "StreamKind").value[0].name = Some("STREAM_KIND_NONE".into());
    assert!(has(&lint(&fds), "L5:"));
}

#[test]
fn a07_l6_required_label_and_reserved_numbers_are_reported() {
    let mut fds = live();
    message_mut(&mut fds, "Hello").field[0].label = Some(Label::Required as i32);
    assert!(has(&lint(&fds), "L6:"));

    for n in [19000, 19500, 19999] {
        let mut fds = live();
        message_mut(&mut fds, "Hello").field[0].number = Some(n);
        assert!(has(&lint(&fds), "L6:"), "{n}");
    }
    // The boundaries just outside the range are allowed.
    for n in [18999, 20000] {
        let mut fds = live();
        message_mut(&mut fds, "Hello").field[0].number = Some(n);
        assert!(!has(&lint(&fds), "L6:"), "{n}");
    }
}

#[test]
fn a07_l7_poll_and_report_rpc_are_reported() {
    for name in ["Poll", "Report"] {
        let mut fds = live();
        method_mut(&mut fds, "Enroll").name = Some(name.into());
        assert!(has(&lint(&fds), "L7:"), "{name}");
    }
}

// ---------------------------------------------------------------------------------------------
// A-12 and A-13: breaking check
// ---------------------------------------------------------------------------------------------

#[test]
fn a12_live_descriptor_has_no_breaking_change_against_the_baseline() {
    assert_eq!(breaking(&baseline(), &live()), Vec::<String>::new());
}

#[test]
fn a12_baseline_is_the_five_rpc_descriptor_without_first_seq() {
    // D9: the baseline must never contain StreamPosition.first_seq.
    let fds = baseline();
    let ix = Index::new(&fds);
    let sp = ix
        .messages
        .get("workbench.node.v1.StreamPosition")
        .expect("StreamPosition");
    assert!(sp.field.iter().all(|f| f.name() != "first_seq"));
    let gw = ix
        .services
        .get("workbench.node.v1.NodeGateway")
        .expect("NodeGateway");
    assert_eq!(gw.method.len(), 5);
    assert_eq!(lint(&fds), Vec::<String>::new());
}

#[test]
fn a12_mutated_copy_of_the_committed_baseline_is_detected() {
    // The live descriptor is compared with a baseline that has one more field and one more
    // enum value than it: the live side "removed" them.
    let live = live();
    let mut base = baseline();
    message_mut(&mut base, "PlatformEvent")
        .field
        .push(FieldDescriptorProto {
            name: Some("scratch".into()),
            number: Some(9000),
            label: Some(Label::Optional as i32),
            r#type: Some(Type::String as i32),
            ..Default::default()
        });
    enum_mut(&mut base, "StreamKind")
        .value
        .push(prost_types::EnumValueDescriptorProto {
            name: Some("STREAM_KIND_SCRATCH".into()),
            number: Some(900),
            ..Default::default()
        });
    let issues = breaking(&base, &live);
    assert!(has(&issues, "field 9000 (scratch) removed"), "{issues:?}");
    assert!(has(&issues, "STREAM_KIND_SCRATCH"), "{issues:?}");
}

#[test]
fn a12_removing_a_field_is_breaking() {
    let base = baseline();
    let mut cur = base.clone();
    let m = message_mut(&mut cur, "PlatformEvent");
    m.field.retain(|f| f.name() != "sequence");
    let issues = breaking(&base, &cur);
    assert!(has(&issues, "PlatformEvent: field"), "{issues:?}");
    assert!(has(&issues, "(sequence) removed"), "{issues:?}");
}

#[test]
fn a12_removing_a_field_and_reserving_its_number_is_allowed() {
    let base = baseline();
    let mut cur = base.clone();
    let m = message_mut(&mut cur, "PlatformEvent");
    let n = m
        .field
        .iter()
        .find(|f| f.name() == "sequence")
        .unwrap()
        .number();
    m.field.retain(|f| f.name() != "sequence");
    m.reserved_range
        .push(prost_types::descriptor_proto::ReservedRange {
            start: Some(n),
            end: Some(n + 1), // end is exclusive
        });
    assert_eq!(breaking(&base, &cur), Vec::<String>::new());
    // A range that stops one short does not cover the number.
    let m = message_mut(&mut cur, "PlatformEvent");
    m.reserved_range[0].end = Some(n);
    assert!(!breaking(&base, &cur).is_empty());
}

#[test]
fn a12_renumbering_a_field_is_breaking() {
    let base = baseline();
    let mut cur = base.clone();
    field_mut(message_mut(&mut cur, "PlatformEvent"), "sequence").number = Some(4000);
    let issues = breaking(&base, &cur);
    assert!(has(&issues, "(sequence) removed"), "{issues:?}");
}

#[test]
fn a12_swapping_two_field_numbers_is_breaking() {
    let base = baseline();
    let mut cur = base.clone();
    let m = message_mut(&mut cur, "EventSource");
    assert!(m.field.len() >= 2);
    let (a, b) = (m.field[0].number(), m.field[1].number());
    m.field[0].number = Some(b);
    m.field[1].number = Some(a);
    assert!(has(&breaking(&base, &cur), "renamed"));
}

#[test]
fn a12_changing_name_type_label_or_oneof_of_a_field_is_breaking() {
    let base = baseline();

    let mut cur = base.clone();
    field_mut(message_mut(&mut cur, "PlatformEvent"), "sequence").name = Some("seq".into());
    assert!(has(&breaking(&base, &cur), "renamed"));

    let mut cur = base.clone();
    field_mut(message_mut(&mut cur, "PlatformEvent"), "sequence").r#type = Some(Type::Int32 as i32);
    assert!(has(&breaking(&base, &cur), "type changed"));

    let mut cur = base.clone();
    field_mut(message_mut(&mut cur, "PlatformEvent"), "source").type_name =
        Some(".workbench.node.v1.Actor".into());
    assert!(has(&breaking(&base, &cur), "type name changed"));

    let mut cur = base.clone();
    field_mut(message_mut(&mut cur, "PlatformEvent"), "sequence").label =
        Some(Label::Repeated as i32);
    assert!(has(&breaking(&base, &cur), "label changed"));

    // Into a real oneof.
    let mut cur = base.clone();
    let m = message_mut(&mut cur, "PlatformEvent");
    let payload = m
        .oneof_decl
        .iter()
        .position(|o| o.name() == "payload")
        .unwrap();
    field_mut(m, "sequence").oneof_index = Some(i32::try_from(payload).unwrap());
    assert!(has(&breaking(&base, &cur), "oneof membership"));

    // Out of a real oneof.
    let mut cur = base.clone();
    field_mut(message_mut(&mut cur, "PlatformEvent"), "node_registered").oneof_index = None;
    assert!(has(&breaking(&base, &cur), "oneof membership"));
}

#[test]
fn a12_field_gaining_or_losing_proto3_optional_is_breaking() {
    let base = baseline();
    // Command.fence and PlatformEvent.workspace_id are `optional` in the committed baseline.
    for (msg, field) in [("Command", "fence"), ("PlatformEvent", "workspace_id")] {
        let mut b = base.clone();
        assert!(
            field_mut(message_mut(&mut b, msg), field).proto3_optional(),
            "{msg}.{field} must be proto3 optional in the baseline"
        );

        // Loses `optional`: the flag and the synthetic oneof go (what `.proto` editing does).
        let mut cur = base.clone();
        let f = field_mut(message_mut(&mut cur, msg), field);
        f.proto3_optional = None;
        f.oneof_index = None;
        let issues = breaking(&base, &cur);
        assert!(
            has(&issues, "presence changed"),
            "{msg}.{field}: {issues:?}"
        );

        // Loses only the flag (synthetic oneof left in place): still detected.
        let mut cur = base.clone();
        field_mut(message_mut(&mut cur, msg), field).proto3_optional = None;
        let issues = breaking(&base, &cur);
        assert!(
            has(&issues, "presence changed"),
            "{msg}.{field}: {issues:?}"
        );

        // Gains `optional`: base is the implicit form, current the explicit one.
        let mut implicit = base.clone();
        let f = field_mut(message_mut(&mut implicit, msg), field);
        f.proto3_optional = None;
        f.oneof_index = None;
        let issues = breaking(&implicit, &base);
        assert!(
            has(&issues, "presence changed"),
            "{msg}.{field}: {issues:?}"
        );
    }
}

#[test]
fn a12_removing_a_message_enum_or_service_is_breaking() {
    let base = baseline();

    let mut cur = base.clone();
    for f in &mut cur.file {
        f.message_type.retain(|m| m.name() != "EventSource");
    }
    assert!(has(
        &breaking(&base, &cur),
        "message workbench.node.v1.EventSource removed"
    ));

    let mut cur = base.clone();
    for f in &mut cur.file {
        f.enum_type.retain(|e| e.name() != "StreamKind");
    }
    assert!(has(
        &breaking(&base, &cur),
        "enum workbench.node.v1.StreamKind removed"
    ));

    let mut cur = base.clone();
    for f in &mut cur.file {
        f.service.clear();
    }
    assert!(has(
        &breaking(&base, &cur),
        "service workbench.node.v1.NodeGateway removed"
    ));
}

#[test]
fn a12_enum_value_removal_or_renumbering_is_breaking() {
    let base = baseline();

    let mut cur = base.clone();
    enum_mut(&mut cur, "EventType").value.pop();
    assert!(has(&breaking(&base, &cur), "disappeared"));

    let mut cur = base.clone();
    enum_mut(&mut cur, "EventType").value[1].number = Some(500);
    let issues = breaking(&base, &cur);
    assert!(
        has(&issues, "disappeared") && has(&issues, "changed number"),
        "{issues:?}"
    );
}

#[test]
fn a12_rpc_removal_or_shape_change_is_breaking() {
    let base = baseline();

    let mut cur = base.clone();
    for s in cur.file.iter_mut().flat_map(|f| f.service.iter_mut()) {
        s.method.retain(|m| m.name() != "FetchSecret");
    }
    assert!(has(&breaking(&base, &cur), "FetchSecret removed"));

    let mut cur = base.clone();
    method_mut(&mut cur, "Enroll").input_type = Some(".workbench.node.v1.NodeInfo".into());
    assert!(has(&breaking(&base, &cur), "request type changed"));

    let mut cur = base.clone();
    method_mut(&mut cur, "Enroll").output_type = Some(".workbench.node.v1.NodeInfo".into());
    assert!(has(&breaking(&base, &cur), "response type changed"));

    let mut cur = base.clone();
    method_mut(&mut cur, "Connect").client_streaming = Some(false);
    assert!(has(&breaking(&base, &cur), "streaming mode changed"));

    let mut cur = base.clone();
    method_mut(&mut cur, "FetchSecret").server_streaming = Some(true);
    assert!(has(&breaking(&base, &cur), "streaming mode changed"));
}

#[test]
fn a13_adding_a_field_with_a_new_number_is_allowed() {
    let base = baseline();
    let mut cur = base.clone();
    message_mut(&mut cur, "PlatformEvent")
        .field
        .push(FieldDescriptorProto {
            name: Some("scratch".into()),
            number: Some(9000),
            label: Some(Label::Optional as i32),
            r#type: Some(Type::String as i32),
            ..Default::default()
        });
    assert_eq!(breaking(&base, &cur), Vec::<String>::new());
}

#[test]
fn a13_adding_a_proto3_optional_field_with_its_synthetic_oneof_is_allowed() {
    let base = baseline();
    let mut cur = base.clone();
    let m = message_mut(&mut cur, "PlatformEvent");
    m.oneof_decl.push(prost_types::OneofDescriptorProto {
        name: Some("_scratch".into()),
        ..Default::default()
    });
    m.field.push(FieldDescriptorProto {
        name: Some("scratch".into()),
        number: Some(9000),
        label: Some(Label::Optional as i32),
        r#type: Some(Type::String as i32),
        oneof_index: Some(i32::try_from(m.oneof_decl.len() - 1).unwrap()),
        proto3_optional: Some(true),
        ..Default::default()
    });
    assert_eq!(breaking(&base, &cur), Vec::<String>::new());
}

#[test]
fn a13_adding_a_message_enum_value_or_rpc_is_allowed() {
    let base = baseline();
    let mut cur = base.clone();
    cur.file
        .iter_mut()
        .find(|f| f.package() == PACKAGE)
        .unwrap()
        .message_type
        .push(DescriptorProto {
            name: Some("Scratch".into()),
            ..Default::default()
        });
    enum_mut(&mut cur, "StreamKind")
        .value
        .push(prost_types::EnumValueDescriptorProto {
            name: Some("STREAM_KIND_SCRATCH".into()),
            number: Some(900),
            ..Default::default()
        });
    for s in cur.file.iter_mut().flat_map(|f| f.service.iter_mut()) {
        s.method.push(MethodDescriptorProto {
            name: Some("Scratch".into()),
            input_type: Some(".workbench.node.v1.Hello".into()),
            output_type: Some(".workbench.node.v1.Hello".into()),
            ..Default::default()
        });
    }
    assert_eq!(breaking(&base, &cur), Vec::<String>::new());
}

#[test]
fn a13_google_imports_are_skipped_by_the_breaking_check() {
    let base = baseline();
    let mut cur = base.clone();
    cur.file.retain(is_ours);
    assert_eq!(breaking(&base, &cur), Vec::<String>::new());
}

/// Messages that carry `command_sha256` since D35 (`docs/specs/WB-001-tasks.md` section 10).
const SHA_FIELD_MESSAGES: [&str; 2] = ["ResolveApprovalPayload", "IpcResolveApproval"];

#[test]
fn a13_adding_command_sha256_to_both_approval_messages_is_allowed() {
    // D35: the live descriptor carries `string command_sha256 = 7` in both messages. A baseline
    // without them (the pre-D35 shape) must be only "added to", never "broken".
    let mut cur = live();
    let mut base = cur.clone();
    for msg in SHA_FIELD_MESSAGES {
        let f = message_mut(&mut cur, msg)
            .field
            .iter()
            .find(|f| f.name() == "command_sha256")
            .unwrap_or_else(|| panic!("{msg}.command_sha256 missing from the live descriptor"));
        assert_eq!(f.number(), 7, "{msg}.command_sha256 number");
        assert_eq!(f.r#type(), Type::String, "{msg}.command_sha256 type");
        assert!(
            !f.proto3_optional(),
            "{msg}.command_sha256 is required, not optional"
        );
        message_mut(&mut base, msg)
            .field
            .retain(|f| f.name() != "command_sha256");
    }
    assert_eq!(breaking(&base, &cur), Vec::<String>::new());
    // The other direction is a removal, hence breaking: the new fields cannot be dropped later.
    let issues = breaking(&cur, &base);
    assert!(
        has(&issues, "field 7 (command_sha256) removed"),
        "{issues:?}"
    );
}
