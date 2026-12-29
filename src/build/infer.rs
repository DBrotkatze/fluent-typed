//! Arguments inferred through message references.
//!
//! A referenced message is formatted with its caller's arguments, so in
//!
//! ```ftl
//! # $name (String)
//! greeting = Hello, { $name }!
//! welcome = { greeting } Welcome back.
//! ```
//!
//! the accessor of `welcome` has to take `$name` too, typed as in `greeting`.

use std::collections::{HashMap, HashSet};

use crate::build::r#gen::param_name;
use crate::build::typed::{ElementKind, Id, Message, RefKind, VarType, Variable};
use crate::contract::split_reference;

/// Messages by `(message, attribute)`.
pub(crate) type ById<'b> = HashMap<(&'b str, Option<&'b str>), &'b Message>;

/// Index messages by id. The first occurrence wins, which is significant when
/// duplicate keys are allowed.
pub(crate) fn index(messages: &[Message]) -> ById<'_> {
    let mut by_id: ById = HashMap::with_capacity(messages.len());
    for m in messages {
        by_id.entry(m.id.key()).or_insert(m);
    }
    by_id
}

/// The messages `msg` references, directly or through other messages, in
/// reference order and without `msg` itself. References that don't resolve are
/// left out, as are those made inside a term, which has its own arguments; the
/// [`Resolver`](crate::contract::Resolver) checks both.
pub(crate) fn referenced_messages<'b>(msg: &'b Message, by_id: &ById<'b>) -> Vec<&'b Message> {
    fn visit<'b>(
        msg: &'b Message,
        by_id: &ById<'b>,
        seen: &mut HashSet<&'b Id>,
        found: &mut Vec<&'b Message>,
    ) {
        for r in msg
            .pattern_refs
            .iter()
            .filter(|r| r.kind == RefKind::Message)
        {
            if let Some(&target) = by_id.get(&split_reference(&r.name))
                && seen.insert(&target.id)
            {
                found.push(target);
                visit(target, by_id, seen, found);
            }
        }
    }
    let mut found = Vec::new();
    visit(msg, by_id, &mut HashSet::from([&msg.id]), &mut found);
    found
}

/// Append to each message's variables the ones that only the messages it
/// references use. A message's own variables, and so the accessors that don't
/// need inference, are left as they are.
///
/// Returns, by message, a description of each inferred variable that can't be
/// one argument: the referenced messages disagree on its type, one of them has
/// it as an `(Element)` gap, or its parameter name is already taken.
pub(crate) fn infer_arguments(messages: &mut [Message]) -> HashMap<Id, Vec<String>> {
    let mut conflicts: HashMap<Id, Vec<String>> = HashMap::new();
    let mut inferred: Vec<(usize, Vec<Variable>)> = Vec::new();

    // Most messages reference no other, and need no work.
    let references = |m: &Message| m.pattern_refs.iter().any(|r| r.kind == RefKind::Message);
    if !messages.iter().any(references) {
        return conflicts;
    }

    let by_id = index(messages);
    for (idx, msg) in messages.iter().enumerate().filter(|(_, m)| references(m)) {
        // Only the first definition of a duplicated key is generated.
        if !std::ptr::eq(by_id[&msg.id.key()], msg) {
            continue;
        }
        let sources = referenced_messages(msg, &by_id);
        let mut clashes = Vec::new();
        // Each inferred variable, with the message that decided its type.
        let mut vars: Vec<(&Variable, &Message)> = Vec::new();
        for &source in &sources {
            for var in &source.variables {
                // Covers its `(Element)` variables too: they are gaps, never
                // passed, so they can't double as arguments.
                if msg.uses_variable(&var.id) {
                    continue;
                }
                match vars.iter_mut().find(|(v, _)| v.id == var.id) {
                    None => vars.push((var, source)),
                    Some(known) if known.0.typ == VarType::Any => *known = (var, source),
                    Some((known, decided_by)) => {
                        if var.typ != VarType::Any && var.typ != known.typ {
                            clashes.push(format!(
                                "${} is ({:?}) in {} but ({:?}) in {}",
                                var.id,
                                known.typ,
                                describe(decided_by),
                                var.typ,
                                describe(source),
                            ));
                        }
                    }
                }
            }
        }

        for (i, (var, source)) in vars.iter().enumerate() {
            // Passing the variable would fill the gap with text.
            let gap = sources.iter().find(|m| {
                m.elements
                    .iter()
                    .any(|e| e.kind == ElementKind::Variable && e.name == var.id)
            });
            if let Some(gap) = gap {
                clashes.push(format!(
                    "${} is (Element) in {} but an argument in {}",
                    var.id,
                    describe(gap),
                    describe(source),
                ));
            }
            // `$user-name` and `$user_name` are one Rust name.
            let name = param_name(var);
            let own = msg.variables.iter().map(|v| (v, msg));
            let taken = own
                .chain(vars[..i].iter().copied())
                .find(|(v, _)| param_name(v) == name);
            if let Some((other, other_source)) = taken {
                clashes.push(format!(
                    "${} in {} and ${} in {} both become the parameter `{name}`",
                    other.id,
                    describe(other_source),
                    var.id,
                    describe(source),
                ));
            }
        }

        if !clashes.is_empty() {
            conflicts.insert(msg.id.clone(), clashes);
        }
        if !vars.is_empty() {
            inferred.push((idx, vars.into_iter().map(|(v, _)| v.clone()).collect()));
        }
    }

    for (idx, vars) in inferred {
        messages[idx].variables.extend(vars);
    }
    conflicts
}

fn describe(msg: &Message) -> String {
    format!("{} ({})", msg.id, msg.location())
}
