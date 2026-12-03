use std::collections::{HashMap, HashSet};

#[path = "ui/specs/spec_input.rs"]
pub(crate) mod spec_input;

#[derive(Default)]
pub struct PlanExpansion {
    manual: HashMap<String, bool>,
    automatic: HashSet<String>,
    graph: bool,
}

impl PlanExpansion {
    pub fn graph(&self) -> bool {
        self.graph
    }

    pub fn set_graph(&mut self, graph: bool) {
        self.graph = graph;
    }
    pub fn select(&mut self, id: &str) {
        self.automatic.insert(id.into());
    }

    pub fn is_open(&self, id: &str) -> bool {
        self.manual
            .get(id)
            .copied()
            .unwrap_or_else(|| self.automatic.contains(id))
    }

    pub fn toggle(&mut self, id: &str) {
        let open = !self.is_open(id);
        self.manual.insert(id.into(), open);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn specs_view_is_retained_with_its_project_without_changing_expansion() {
        let mut first = PlanExpansion::default();
        let second = PlanExpansion::default();
        first.select("core");
        first.set_graph(true);
        assert!(first.graph());
        assert!(!second.graph());
        first.toggle("core");
        first.set_graph(false);
        assert!(!first.is_open("core"));
        assert!(!first.graph());
    }

    #[test]
    fn selection_accumulates_open_rows_but_preserves_chevron_choices() {
        let mut tree = PlanExpansion::default();
        tree.select("t1");
        assert!(tree.is_open("t1"));
        tree.select("t2");
        assert!(tree.is_open("t1"));
        assert!(tree.is_open("t2"));
        tree.toggle("t1");
        tree.select("t3");
        assert!(!tree.is_open("t1"));
        assert!(tree.is_open("t2"));
        assert!(tree.is_open("t3"));
        tree.toggle("t3");
        tree.select("t2");
        tree.select("t3");
        assert!(!tree.is_open("t3"));
        tree.select("t1");
        assert!(!tree.is_open("t1"));
        tree.toggle("t1");
        tree.select("t2");
        assert!(tree.is_open("t1"));
    }
}
