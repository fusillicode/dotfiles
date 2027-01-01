//! Atomic blocks and precedence relationships, with stable source-order ties.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::collections::HashSet;
use std::collections::VecDeque;
use std::iter;

use rustc_span::Symbol;

use super::ItemGroup;
use super::ItemOrder;
use super::ItemOrderingConstraint;
use super::ItemOrderingConstraintKind;
use super::OrderingItem;
use super::OrderingSection;
use super::VisibilityClass;
use super::syntax::MacroRole;

pub fn compute_required_item_order(
    items: &[&OrderingItem],
    in_tests: bool,
    module_scope: bool,
) -> Result<ItemOrder, String> {
    let mut blocks = AtomicItemBlocks {
        members: (0..items.len()).map(|index| vec![index]).collect(),
        constraints: Vec::new(),
    };

    merge_type_impl_blocks(items, &mut blocks)?;
    let sections = items.iter().map(|item| item.section(in_tests)).collect::<Vec<_>>();

    let fn_indices_by_name = unique_fn_indices_by_name(items);
    let helper_call_graph = build_private_helper_call_graph(items, &fn_indices_by_name, &sections);
    merge_recursive_fn_blocks(items, &helper_call_graph, &mut blocks);

    let mut precedence_graph = BlockPrecedenceGraph {
        outgoing_edges: (0..blocks.members.len()).map(|_| Vec::new()).collect(),
        constraints: Vec::new(),
    };

    add_macro_source_order_constraints(items, &blocks, &mut precedence_graph);
    add_section_group_visibility_constraints(items, &sections, module_scope, &blocks, &mut precedence_graph);
    add_caller_before_helper_constraints(items, &blocks, &helper_call_graph, &mut precedence_graph);

    let required_block_order = match precedence_graph.stable_topological_order() {
        Ok(required_block_order) => required_block_order,
        Err(unresolved_blocks) => {
            let cycle_labels: Vec<_> = precedence_graph
                .find_cycle(&unresolved_blocks)
                .iter()
                .filter_map(|&block_index| {
                    blocks
                        .members
                        .get(block_index)
                        .and_then(|members| members.first())
                        .and_then(|&item_index| items.get(item_index))
                })
                .map(|item| item.label.as_str())
                .collect();

            return Err(format!("cycle [{}]", cycle_labels.join(" -> ")));
        }
    };

    blocks.into_item_order(items, &required_block_order, precedence_graph.constraints)
}

struct AtomicItemBlocks {
    // Blocks always appear in order of their earliest source item.
    members: Vec<Vec<usize>>,
    constraints: Vec<ItemOrderingConstraint>,
}

impl AtomicItemBlocks {
    fn block_index_containing_item(&self, item_index: usize) -> Option<usize> {
        self.members.iter().position(|members| members.contains(&item_index))
    }

    fn merge(&mut self, members: Vec<usize>) {
        for &[before_item_index, after_item_index] in members.array_windows() {
            self.constraints.push(ItemOrderingConstraint {
                before_item_index,
                after_item_index,
                kind: ItemOrderingConstraintKind::Adjacency,
            });
        }

        self.members
            .retain(|block| !block.iter().any(|item| members.contains(item)));

        self.members.push(members);
        self.members.sort_by_key(|block| block.iter().min().copied());
    }

    fn into_item_order(
        mut self,
        items: &[&OrderingItem],
        block_order: &[usize],
        precedence_constraints: Vec<ItemOrderingConstraint>,
    ) -> Result<ItemOrder, String> {
        self.constraints.extend(precedence_constraints);

        let required_item_order = block_order
            .iter()
            .filter_map(|&block_index| self.members.get(block_index))
            .flatten()
            .copied()
            .collect();

        ItemOrder::new(items.len(), required_item_order, &self.constraints)
    }
}

fn add_macro_source_order_constraints(
    items: &[&OrderingItem],
    blocks: &AtomicItemBlocks,
    precedence_graph: &mut BlockPrecedenceGraph,
) {
    // Rustfmt can split grouped macro re-exports. Keep adjacent imports on
    // the same side of each textual macro binding.
    let groups = items.chunk_by(|a, b| a.group == ItemGroup::Use && b.group == ItemGroup::Use);

    let roles: Vec<_> = groups
        .flat_map(|group| {
            let role = group
                .iter()
                .map(|item| item.macro_role)
                .max()
                .unwrap_or(MacroRole::Unrelated);

            iter::repeat_n(role, group.len())
        })
        .collect();

    for (before_item_index, &before) in roles.iter().enumerate() {
        for (after_item_index, &after) in roles.iter().enumerate().skip(before_item_index.saturating_add(1)) {
            if !before.must_keep_order(after) {
                continue;
            }

            let kind = ItemOrderingConstraintKind::MacroBindingPreservation;

            // Grouping a type or recursive helpers must also preserve the
            // bindings of members that end up in the same atomic block.
            precedence_graph.constraints.push(ItemOrderingConstraint {
                before_item_index,
                after_item_index,
                kind,
            });

            if let (Some(before), Some(after)) = (
                blocks.block_index_containing_item(before_item_index),
                blocks.block_index_containing_item(after_item_index),
            ) {
                precedence_graph.add_precedence(before, after, kind, blocks);
            }
        }
    }
}

struct BlockPrecedenceEdge {
    successor_block_index: usize,
    kind: ItemOrderingConstraintKind,
}

struct BlockPrecedenceGraph {
    outgoing_edges: Vec<Vec<BlockPrecedenceEdge>>,
    constraints: Vec<ItemOrderingConstraint>,
}

impl BlockPrecedenceGraph {
    fn add_precedence(
        &mut self,
        before_block_index: usize,
        after_block_index: usize,
        kind: ItemOrderingConstraintKind,
        blocks: &AtomicItemBlocks,
    ) {
        if before_block_index == after_block_index {
            return;
        }

        if matches!(kind, ItemOrderingConstraintKind::PreferredOrder)
            && self.has_macro_preserving_path(after_block_index, before_block_index)
        {
            return;
        }

        if let Some(outgoing_edges) = self.outgoing_edges.get_mut(before_block_index)
            && !outgoing_edges
                .iter()
                .any(|edge| edge.successor_block_index == after_block_index)
        {
            outgoing_edges.push(BlockPrecedenceEdge {
                successor_block_index: after_block_index,
                kind,
            });

            if let (Some(before_item_index), Some(after_item_index)) = (
                blocks.members.get(before_block_index).and_then(|m| m.last()),
                blocks.members.get(after_block_index).and_then(|m| m.first()),
            ) {
                self.constraints.push(ItemOrderingConstraint {
                    before_item_index: *before_item_index,
                    after_item_index: *after_item_index,
                    kind,
                });
            }
        }
    }

    fn has_macro_preserving_path(&self, start: usize, target: usize) -> bool {
        let mut pending = VecDeque::from([(start, false)]);
        let mut visited = HashSet::from([(start, false)]);

        while let Some((block_index, preserves_macro_order)) = pending.pop_front() {
            for edge in self.outgoing_edges.get(block_index).into_iter().flatten() {
                let preserves_macro_order =
                    preserves_macro_order || matches!(edge.kind, ItemOrderingConstraintKind::MacroBindingPreservation);

                let successor = (edge.successor_block_index, preserves_macro_order);

                if successor == (target, true) {
                    return true;
                }

                if visited.insert(successor) {
                    pending.push_back(successor);
                }
            }
        }

        false
    }

    fn stable_topological_order(&self) -> Result<Vec<usize>, Vec<usize>> {
        let mut incoming_edge_counts = vec![0_usize; self.outgoing_edges.len()];

        for edge in self.outgoing_edges.iter().flatten() {
            if let Some(count) = incoming_edge_counts.get_mut(edge.successor_block_index) {
                *count = count.saturating_add(1);
            }
        }

        // Block indices follow source order, which breaks ties between ready blocks.
        let mut ready_blocks: BTreeSet<_> = incoming_edge_counts
            .iter()
            .enumerate()
            .filter(|(_, count)| **count == 0)
            .map(|(block_index, _)| block_index)
            .collect();

        let mut block_order = Vec::new();

        while let Some(next_block_index) = ready_blocks.pop_first() {
            block_order.push(next_block_index);

            for edge in self.outgoing_edges.get(next_block_index).into_iter().flatten() {
                if let Some(count) = incoming_edge_counts.get_mut(edge.successor_block_index) {
                    *count = count.saturating_sub(1);

                    if *count == 0 {
                        ready_blocks.insert(edge.successor_block_index);
                    }
                }
            }
        }

        if block_order.len() == self.outgoing_edges.len() {
            return Ok(block_order);
        }

        Err(incoming_edge_counts
            .iter()
            .enumerate()
            .filter(|(_, count)| **count > 0)
            .map(|(block_index, _)| block_index)
            .collect())
    }

    fn find_cycle(&self, unresolved_blocks: &[usize]) -> Vec<usize> {
        for &start_block_index in unresolved_blocks {
            let mut pending_paths = VecDeque::from([vec![start_block_index]]);
            let mut visited = HashSet::from([start_block_index]);

            while let Some(path) = pending_paths.pop_front() {
                let Some(&last_block_index) = path.last() else {
                    continue;
                };

                for edge in self.outgoing_edges.get(last_block_index).into_iter().flatten() {
                    let next_block_index = edge.successor_block_index;

                    if !unresolved_blocks.contains(&next_block_index) {
                        continue;
                    }

                    let mut extended_path = path.clone();
                    extended_path.push(next_block_index);

                    if next_block_index == start_block_index {
                        return extended_path;
                    }

                    if visited.insert(next_block_index) {
                        pending_paths.push_back(extended_path);
                    }
                }
            }
        }

        Vec::new()
    }
}

fn merge_type_impl_blocks(items: &[&OrderingItem], blocks: &mut AtomicItemBlocks) -> Result<(), String> {
    let mut declaration_indices_by_name: HashMap<Symbol, Vec<usize>> = HashMap::new();

    for (source_item_index, item) in items.iter().enumerate() {
        if let Some(name) = item.type_name {
            declaration_indices_by_name
                .entry(name)
                .or_default()
                .push(source_item_index);
        }
    }

    let mut impl_indices_by_declaration: BTreeMap<usize, (Vec<usize>, Vec<usize>)> = BTreeMap::new();

    for (source_item_index, item) in items.iter().enumerate() {
        let Some((name, trait_impl)) = item.impl_target else {
            continue;
        };

        let Some(candidate_declarations) = declaration_indices_by_name.get(&name) else {
            continue;
        };

        let selected_declaration_index = if candidate_declarations.len() == 1 {
            candidate_declarations.first().copied()
        } else {
            candidate_declarations
                .iter()
                .rev()
                .copied()
                .find(|&selected_declaration_index| selected_declaration_index < source_item_index)
        };

        let Some(selected_declaration_index) = selected_declaration_index else {
            return Err(format!(
                "impl {name} has multiple declarations and no preceding declaration"
            ));
        };

        let (inherent_impl_indices, trait_impl_indices) = impl_indices_by_declaration
            .entry(selected_declaration_index)
            .or_default();

        if trait_impl {
            trait_impl_indices.push(source_item_index);
        } else {
            inherent_impl_indices.push(source_item_index);
        }
    }

    for (selected_declaration_index, (inherent_impl_indices, trait_impl_indices)) in impl_indices_by_declaration {
        let members = iter::once(selected_declaration_index)
            .chain(inherent_impl_indices)
            .chain(trait_impl_indices)
            .collect();

        blocks.merge(members);
    }

    Ok(())
}

fn unique_fn_indices_by_name(items: &[&OrderingItem]) -> HashMap<Symbol, usize> {
    let mut fn_indices_by_name = HashMap::new();
    let mut ambiguous_fn_names = HashSet::new();

    for (source_item_index, item) in items.iter().enumerate() {
        if let Some(name) = item.fn_name
            && fn_indices_by_name.insert(name, source_item_index).is_some()
        {
            ambiguous_fn_names.insert(name);
        }
    }

    for name in ambiguous_fn_names {
        fn_indices_by_name.remove(&name);
    }

    fn_indices_by_name
}

fn build_private_helper_call_graph(
    items: &[&OrderingItem],
    fn_indices_by_name: &HashMap<Symbol, usize>,
    sections: &[OrderingSection],
) -> Vec<Vec<usize>> {
    items
        .iter()
        .zip(sections)
        .map(|(item, section)| {
            let mut callee_item_indices: Vec<_> = item
                .calls
                .iter()
                .filter_map(|name| fn_indices_by_name.get(name).copied())
                .filter(|&callee_item_index| {
                    items.get(callee_item_index).is_some_and(|callee_item| {
                        sections.get(callee_item_index) == Some(section)
                            && callee_item.visibility == Some(VisibilityClass::Private)
                    })
                })
                .collect();

            callee_item_indices.sort_unstable();
            callee_item_indices.dedup();

            callee_item_indices
        })
        .collect()
}

fn merge_recursive_fn_blocks(items: &[&OrderingItem], helper_call_graph: &[Vec<usize>], blocks: &mut AtomicItemBlocks) {
    let private_fn_graph: Vec<&[usize]> = items
        .iter()
        .zip(helper_call_graph)
        .map(|(item, callee_item_indices)| {
            if item.fn_name.is_some() && item.visibility == Some(VisibilityClass::Private) {
                callee_item_indices.as_slice()
            } else {
                &[]
            }
        })
        .collect();

    let mut reverse_call_graph = vec![Vec::new(); private_fn_graph.len()];

    for (caller_item_index, &callee_item_indices) in private_fn_graph.iter().enumerate() {
        for &callee_item_index in callee_item_indices {
            if let Some(callers) = reverse_call_graph.get_mut(callee_item_index) {
                callers.push(caller_item_index);
            }
        }
    }

    let mut visited = vec![false; private_fn_graph.len()];
    let mut finish_order = Vec::new();

    for item_index in 0..private_fn_graph.len() {
        record_graph_finish_order(item_index, &private_fn_graph, &mut visited, &mut finish_order);
    }

    visited.fill(false);

    for item_index in finish_order.into_iter().rev() {
        if visited.get(item_index).copied().unwrap_or(false) {
            continue;
        }

        let mut recursive_item_indices = Vec::new();

        collect_reachable_component(
            item_index,
            &reverse_call_graph,
            &mut visited,
            &mut recursive_item_indices,
        );

        if recursive_item_indices.len() > 1 {
            recursive_item_indices.sort_unstable();
            blocks.merge(recursive_item_indices);
        }
    }
}

fn record_graph_finish_order(
    start_item_index: usize,
    graph: &[&[usize]],
    visited: &mut [bool],
    finish_order: &mut Vec<usize>,
) {
    let mut stack = vec![(start_item_index, false)];

    while let Some((item_index, successors_visited)) = stack.pop() {
        if successors_visited {
            finish_order.push(item_index);
            continue;
        }

        let Some(visited_node) = visited.get_mut(item_index).filter(|visited| !**visited) else {
            continue;
        };

        *visited_node = true;
        stack.push((item_index, true));

        if let Some(successor_items) = graph.get(item_index) {
            stack.extend(successor_items.iter().rev().map(|&successor| (successor, false)));
        }
    }
}

fn collect_reachable_component(
    start_item_index: usize,
    graph: &[Vec<usize>],
    visited: &mut [bool],
    component_items: &mut Vec<usize>,
) {
    let mut stack = vec![start_item_index];

    while let Some(item_index) = stack.pop() {
        let Some(visited_node) = visited.get_mut(item_index).filter(|visited| !**visited) else {
            continue;
        };

        *visited_node = true;
        component_items.push(item_index);

        if let Some(successor_items) = graph.get(item_index) {
            stack.extend(successor_items.iter().rev().copied());
        }
    }
}

fn add_section_group_visibility_constraints(
    items: &[&OrderingItem],
    sections: &[OrderingSection],
    module_scope: bool,
    blocks: &AtomicItemBlocks,
    precedence_graph: &mut BlockPrecedenceGraph,
) {
    // Prefer normal placement of later item groups before displacing an earlier group around macros.
    let mut ranked_blocks: Vec<_> = blocks.members.iter().enumerate().collect();

    ranked_blocks.sort_by_key(|(_, members)| {
        Reverse(
            members
                .first()
                .and_then(|&index| items.get(index))
                .map(|item| item.group_key()),
        )
    });

    for (before_block, members) in ranked_blocks {
        let Some((&index, item)) = members.first().and_then(|index| Some((index, items.get(*index)?))) else {
            continue;
        };

        for (after_block, following) in blocks.members.iter().enumerate() {
            let Some((&other_index, other)) = following.first().and_then(|index| Some((index, items.get(*index)?)))
            else {
                continue;
            };

            let kind = precedence_between(
                item,
                other,
                sections.get(index),
                sections.get(other_index),
                module_scope,
            );

            if let Some(kind) = kind {
                precedence_graph.add_precedence(before_block, after_block, kind, blocks);
            }
        }
    }
}

fn precedence_between(
    item: &OrderingItem,
    other: &OrderingItem,
    section: Option<&OrderingSection>,
    other_section: Option<&OrderingSection>,
    module_scope: bool,
) -> Option<ItemOrderingConstraintKind> {
    let (section, other_section) = (section?, other_section?);

    if section != other_section {
        return (section < other_section).then_some(match other_section {
            OrderingSection::InlineModules | OrderingSection::TestsModule => {
                ItemOrderingConstraintKind::InlineModuleOrder
            }
            OrderingSection::LeadingItems | OrderingSection::TrailingFns => ItemOrderingConstraintKind::PreferredOrder,
        });
    }

    if let (Some(name), Some(other_name)) = (item.inline_module, other.inline_module) {
        return (name.as_str() < other_name.as_str()).then_some(ItemOrderingConstraintKind::InlineModuleOrder);
    }

    if module_scope && item.group_key() < other.group_key() {
        return Some(ItemOrderingConstraintKind::PreferredOrder);
    }

    let compare_visibility = if module_scope {
        item.group_key() == other.group_key() && item.allows_visibility_order() && other.allows_visibility_order()
    } else {
        item.fn_name.is_some() && other.fn_name.is_some()
    };

    (compare_visibility && item.visibility? < other.visibility?).then_some(ItemOrderingConstraintKind::PreferredOrder)
}

fn add_caller_before_helper_constraints(
    items: &[&OrderingItem],
    blocks: &AtomicItemBlocks,
    helper_call_graph: &[Vec<usize>],
    precedence_graph: &mut BlockPrecedenceGraph,
) {
    let mut helpers: Vec<_> = blocks
        .members
        .iter()
        .enumerate()
        .filter_map(|(index, members)| {
            let item = items.get(*members.first()?)?;
            let name = item.fn_name.as_ref()?.as_str();

            (item.visibility == Some(VisibilityClass::Private)).then_some((name, index, members))
        })
        .collect();

    // When caller preferences compete across a macro binding, give the same
    // helper priority after a move. Caller selection still follows source order.
    helpers.sort_unstable_by_key(|&(name, _, _)| name);

    for (_, helper_block_index, members) in helpers {
        let preferred_caller = blocks
            .members
            .iter()
            .enumerate()
            .filter(|(caller_block_index, caller_members)| {
                *caller_block_index != helper_block_index
                    && caller_members.iter().any(|&index| {
                        helper_call_graph.get(index).is_some_and(|callee_item_indices| {
                            callee_item_indices
                                .iter()
                                .any(|callee_item_index| members.contains(callee_item_index))
                        })
                    })
            })
            .min_by_key(|(caller_block_index, caller_members)| {
                let is_public = caller_members
                    .first()
                    .and_then(|&index| items.get(index))
                    .is_some_and(|item| item.visibility == Some(VisibilityClass::Public));

                (!is_public, *caller_block_index)
            });

        if let Some((caller_block_index, _)) = preferred_caller {
            precedence_graph.add_precedence(
                caller_block_index,
                helper_block_index,
                ItemOrderingConstraintKind::PreferredOrder,
                blocks,
            );
        }
    }
}
