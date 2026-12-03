use crate::daemon::{State, TaskInfo};
use crate::plan_expansion::spec_input::SpecInputState;
use std::collections::{HashMap, HashSet, VecDeque};

pub(super) struct Node<'a> {
    pub task: &'a TaskInfo,
    pub depth: usize,
}

#[derive(Default)]
pub(super) struct Graph<'a> {
    pub nodes: Vec<Node<'a>>,
    pub edges: Vec<(&'a str, &'a str)>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum NodeState<'a> {
    Landed,
    Running,
    NeedsYou,
    Waiting(&'a str),
    Blocked(&'a str),
    Draft,
    Other,
}

pub(super) fn project(state: &State) -> Graph<'_> {
    let tasks: Vec<_> = state
        .tasks
        .iter()
        .filter(|task| super::super::spec_tree::spec_task(state, task))
        .collect();
    let by_id: HashMap<_, _> = tasks
        .iter()
        .enumerate()
        .map(|(index, task)| (task.id.as_str(), index))
        .collect();
    let mut included = HashSet::new();
    let mut unique = HashSet::new();
    let mut edges = Vec::new();
    let mut children = vec![Vec::new(); tasks.len()];
    let mut remaining = vec![0; tasks.len()];
    for (dependent, task) in tasks.iter().enumerate() {
        if !task.input_task_ids.is_empty() || task.input_state != SpecInputState::None {
            included.insert(dependent);
        }
        for id in &task.input_task_ids {
            let Some(&input) = by_id.get(id.as_str()) else {
                continue;
            };
            if input == dependent || !unique.insert((input, dependent)) {
                continue;
            }
            included.insert(input);
            included.insert(dependent);
            children[input].push(dependent);
            remaining[dependent] += 1;
            edges.push((tasks[input].id.as_str(), task.id.as_str()));
        }
    }
    let mut depths = vec![0; tasks.len()];
    let mut ready: VecDeque<_> = remaining
        .iter()
        .enumerate()
        .filter_map(|(index, count)| (*count == 0).then_some(index))
        .collect();
    while let Some(input) = ready.pop_front() {
        for &dependent in &children[input] {
            depths[dependent] = depths[dependent].max(depths[input] + 1);
            remaining[dependent] -= 1;
            if remaining[dependent] == 0 {
                ready.push_back(dependent);
            }
        }
    }
    let mut nodes: Vec<_> = tasks
        .into_iter()
        .enumerate()
        .filter(|(index, _)| included.contains(index))
        .map(|(index, task)| Node {
            task,
            depth: depths[index],
        })
        .collect();
    nodes.sort_by_key(|node| node.depth);
    Graph { nodes, edges }
}

pub(super) fn node_state(task: &TaskInfo) -> NodeState<'_> {
    if (task.settled
        && task
            .merge
            .as_ref()
            .is_some_and(|merge| merge.state == "merged"))
        || matches!(
            task.workspace_status.key.as_str(),
            "merged" | "settled_merged"
        )
    {
        return NodeState::Landed;
    }
    if task.dispatched_at.is_none() && !task.settled {
        match &task.input_state {
            SpecInputState::Waiting { name } => return NodeState::Waiting(name),
            SpecInputState::Blocked { reason } => return NodeState::Blocked(reason),
            _ => {}
        }
    }
    if task.workspace_status.needs_you() && !task.settled {
        NodeState::NeedsYou
    } else if task.workspace_status.glyph().is_empty() && !task.settled {
        NodeState::Running
    } else if task.status == "draft" && !task.settled {
        NodeState::Draft
    } else {
        NodeState::Other
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan_expansion::spec_input::SpecInputState;
    use crate::ui::test_support::state;
    use core::prelude::v1::test;

    fn task(id: &str, inputs: &[&str]) -> TaskInfo {
        TaskInfo {
            id: id.into(),
            spec_file: Some(format!(".treadle/tasks/{id}.md")),
            input_task_ids: inputs.iter().map(|id| (*id).into()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn graph_membership_includes_inputs_and_dependents_only() {
        let mut manual = task("manual", &["a"]);
        manual.manual = true;
        let mut review = task("review", &["a"]);
        review.review_of = Some("b".into());
        let state = state(
            vec![],
            vec![
                task("a", &[]),
                task("b", &["a"]),
                task("isolated", &[]),
                manual,
                review,
            ],
        );
        assert_eq!(
            project(&state)
                .nodes
                .iter()
                .map(|n| n.task.id.as_str())
                .collect::<Vec<_>>(),
            ["a", "b"]
        );
    }

    #[test]
    fn graph_layers_use_longest_path_and_left_to_right_order() {
        let state = state(
            vec![],
            vec![
                task("d", &["a", "c"]),
                task("c", &["b"]),
                task("b", &["a"]),
                task("a", &[]),
            ],
        );
        assert_eq!(
            project(&state)
                .nodes
                .iter()
                .map(|n| (n.task.id.as_str(), n.depth))
                .collect::<Vec<_>>(),
            [("a", 0), ("b", 1), ("c", 2), ("d", 3)]
        );
    }

    #[test]
    fn graph_edges_point_from_each_input_to_its_dependent_once() {
        let state = state(
            vec![],
            vec![
                task("a", &[]),
                task("b", &["a", "a"]),
                task("c", &["a", "b"]),
            ],
        );
        assert_eq!(project(&state).edges, [("a", "b"), ("a", "c"), ("b", "c")]);
    }

    #[test]
    fn graph_is_empty_without_dependencies() {
        let state = state(vec![], vec![task("a", &[]), task("b", &[])]);
        assert!(project(&state).nodes.is_empty());
        assert!(project(&state).edges.is_empty());
    }

    #[test]
    fn graph_maps_verified_landing_activity_and_input_states() {
        let mut task = task("b", &["a"]);
        task.input_state = SpecInputState::Waiting { name: "a".into() };
        assert_eq!(node_state(&task), NodeState::Waiting("a"));
        task.input_state = SpecInputState::Blocked {
            reason: "a was settled without merging".into(),
        };
        assert_eq!(
            node_state(&task),
            NodeState::Blocked("a was settled without merging")
        );
        task.input_state = SpecInputState::Ready;
        task.status = "draft".into();
        assert_eq!(node_state(&task), NodeState::Draft);
        task.dispatched_at = Some(1);
        task.workspace_status = crate::workspace_status::WorkspaceStatus::new("working");
        assert_eq!(node_state(&task), NodeState::Running);
        task.merge = Some(crate::daemon::MergeRecord {
            state: "merged".into(),
            ..Default::default()
        });
        assert_eq!(
            node_state(&task),
            NodeState::Running,
            "an earlier landing cannot hide current work"
        );
        task.merge = None;
        task.workspace_status = crate::workspace_status::WorkspaceStatus::new("waiting");
        assert_eq!(node_state(&task), NodeState::NeedsYou);
        task.workspace_status = crate::workspace_status::WorkspaceStatus::new("settled");
        task.settled = true;
        assert_eq!(
            node_state(&task),
            NodeState::Other,
            "settled alone does not prove landing"
        );
        task.merge = Some(crate::daemon::MergeRecord {
            state: "merged".into(),
            ..Default::default()
        });
        assert_eq!(node_state(&task), NodeState::Landed);
    }

    #[test]
    fn input_state_decodes_all_contract_variants() {
        for (json, expected) in [
            (r#"{"state":"none"}"#, SpecInputState::None),
            (r#"{"state":"ready"}"#, SpecInputState::Ready),
            (
                r#"{"state":"waiting","name":"Core"}"#,
                SpecInputState::Waiting {
                    name: "Core".into(),
                },
            ),
            (
                r#"{"state":"blocked","reason":"Unlanded"}"#,
                SpecInputState::Blocked {
                    reason: "Unlanded".into(),
                },
            ),
        ] {
            assert_eq!(
                serde_json::from_str::<SpecInputState>(json).unwrap(),
                expected
            );
        }
        let legacy: TaskInfo = serde_json::from_value(serde_json::json!({
            "id": "old", "title": "Legacy task", "status": "draft", "has_terminal": false
        }))
        .unwrap();
        assert_eq!(legacy.input_state, SpecInputState::None);
        assert!(legacy.input_task_ids.is_empty());
        assert!(legacy.spec_id.is_none());
    }
}
