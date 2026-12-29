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

use crate::build::typed::{ElementKind, Id, Message, RefKind, VarType, Variable};
use crate::contract::split_reference;

/// Messages by `(message, attribute)`.
pub(crate) type ById<'b> = HashMap<(&'b str, Option<&'b str>), &'b Message>;

/// Index messages by id. The first occurrence wins, which is significant when
/// duplicate keys are allowed.
pub(crate) fn index(messages: &[Message]) -> ById<'_> {
    let mut by_id: ById = HashMap::with_capacity(messages.len());
    for m in messages {
        by_id
            .entry((m.id.message.as_str(), m.id.attribute.as_deref()))
            .or_insert(m);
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
/// Returns, by message, a description of each inferred variable whose type the
/// referenced messages disagree on.
pub(crate) fn infer_arguments(messages: &mut [Message]) -> HashMap<Id, Vec<String>> {
    let mut conflicts: HashMap<Id, Vec<String>> = HashMap::new();
    let mut inferred: Vec<(usize, Vec<Variable>)> = Vec::new();

    let by_id = index(messages);
    for (idx, msg) in messages.iter().enumerate() {
        // Each inferred variable, with the message that decided its type.
        let mut vars: Vec<(Variable, &Message)> = Vec::new();
        for source in referenced_messages(msg, &by_id) {
            for var in &source.variables {
                // An `(Element)` variable is a gap, never passed, so it can't
                // double as an argument.
                let is_element = msg
                    .elements
                    .iter()
                    .any(|e| e.kind == ElementKind::Variable && e.name == var.id);
                if is_element || msg.uses_variable(&var.id) {
                    continue;
                }
                match vars.iter_mut().find(|(v, _)| v.id == var.id) {
                    None => vars.push((var.clone(), source)),
                    Some(known) if known.0.typ == VarType::Any => *known = (var.clone(), source),
                    Some((known, decided_by)) => {
                        if var.typ != VarType::Any && var.typ != known.typ {
                            conflicts.entry(msg.id.clone()).or_default().push(format!(
                                "${} is ({:?}) in {} ({}:{}) but ({:?}) in {} ({}:{})",
                                var.id,
                                known.typ,
                                decided_by.id,
                                decided_by.file,
                                decided_by.line,
                                var.typ,
                                source.id,
                                source.file,
                                source.line,
                            ));
                        }
                    }
                }
            }
        }
        if !vars.is_empty() {
            inferred.push((idx, vars.into_iter().map(|(v, _)| v).collect()));
        }
    }

    for (idx, vars) in inferred {
        messages[idx].variables.extend(vars);
    }
    conflicts
}
