//! An agent's own task list, as step states only (ARCHITECTURE §9.2). The hook client turns a
//! plan tool's input into one `PlanOp`; the session table applies it. A step's text is never
//! read into an op, so it reaches neither the pipe nor the log. Pure.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Steps kept per session; later ones are not counted.
pub const MAX_STEPS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    Pending,
    Active,
    Done,
    /// Deleted from the list: not counted, but later ids still line up.
    Gone,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanOp {
    /// The whole list.
    Set(Vec<Step>),
    /// One more step at the end.
    Add,
    /// Step `id` (1-based) is now in this state.
    Mark(u32, Step),
    /// The active step is done and the next pending one starts.
    Advance,
    /// These steps are done; `start` is active.
    Move { done: Vec<u32>, start: Option<u32> },
    /// Everything is done.
    Finish,
}

/// "completed" / "in_progress" / "pending" (Claude Code, Codex and the desktop app agree).
fn step(status: Option<&str>) -> Step {
    match status {
        Some("completed" | "done") => Step::Done,
        Some("in_progress") => Step::Active,
        Some("deleted" | "cancelled") => Step::Gone,
        _ => Step::Pending,
    }
}

fn steps(list: Option<&Value>) -> Option<PlanOp> {
    let v: Vec<Step> = list?
        .as_array()?
        .iter()
        .take(MAX_STEPS)
        .map(|s| step(s.get("status").and_then(Value::as_str)))
        .collect();
    Some(PlanOp::Set(v))
}

/// A step id: a number, or a number written as text.
fn id(v: Option<&Value>) -> Option<u32> {
    let v = v?;
    v.as_u64()
        .or_else(|| v.as_str()?.trim().trim_start_matches('#').parse().ok())
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| (1..=MAX_STEPS as u32).contains(n))
}

/// What a finished tool call did to the agent's task list, if it is a plan tool. Pure.
pub fn op_of(tool: &str, input: &Value) -> Option<PlanOp> {
    match tool {
        "TodoWrite" => steps(input.get("todos")),
        // Codex.
        "update_plan" => steps(input.get("plan")),
        "TaskCreate" => Some(PlanOp::Add),
        "TaskUpdate" => {
            let at = id(input.get("taskId"))?;
            // An edit of the text or the owner carries no status.
            let s = input.get("status").and_then(Value::as_str)?;
            Some(PlanOp::Mark(at, step(Some(s))))
        }
        // The Claude desktop app's task list.
        "mcp__ccd_turn__update_plan" => {
            if input.get("items").is_some() {
                return steps(input.get("items"));
            }
            if input.get("advance").and_then(Value::as_bool) == Some(true) {
                return Some(PlanOp::Advance);
            }
            let done: Vec<u32> = input
                .get("done")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .take(MAX_STEPS)
                        .filter_map(|v| id(Some(v)))
                        .collect()
                })
                .unwrap_or_default();
            let start = id(input.get("start"));
            (!done.is_empty() || start.is_some()).then_some(PlanOp::Move { done, start })
        }
        "mcp__ccd_turn__wrap_up" => Some(PlanOp::Finish),
        _ => None,
    }
}

/// A session's list. Empty: the agent keeps none.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan(Vec<Step>);

impl Plan {
    pub fn apply(&mut self, op: &PlanOp) {
        match op {
            PlanOp::Set(v) => {
                self.0.clone_from(v);
                self.0.truncate(MAX_STEPS);
            }
            PlanOp::Add => {
                // A list that is all done is over: this step starts the next one. Its slots
                // stay as Gone, because the agent goes on counting ids.
                if self.complete() {
                    self.0.fill(Step::Gone);
                }
                if self.0.len() < MAX_STEPS {
                    self.0.push(Step::Pending);
                }
            }
            PlanOp::Mark(at, s) => self.set(*at, *s),
            PlanOp::Advance => {
                let at = self.0.iter().position(|s| *s == Step::Active);
                if let Some(i) = at {
                    self.0[i] = Step::Done;
                }
                let from = at.unwrap_or(0);
                if let Some(n) = self.0[from..].iter().position(|s| *s == Step::Pending) {
                    self.0[from + n] = Step::Active;
                }
            }
            PlanOp::Move { done, start } => {
                for &d in done {
                    self.set(d, Step::Done);
                }
                if let Some(s) = start {
                    self.set(*s, Step::Active);
                }
            }
            PlanOp::Finish => {
                for s in self.0.iter_mut().filter(|s| **s != Step::Gone) {
                    *s = Step::Done;
                }
            }
        }
    }

    /// Step `at` (1-based). Steps before it that Pilox never saw (it started later than the
    /// agent) exist, so they are added as pending.
    fn set(&mut self, at: u32, s: Step) {
        let i = at as usize;
        if i == 0 || i > MAX_STEPS {
            return;
        }
        if self.0.len() < i {
            self.0.resize(i, Step::Pending);
        }
        self.0[i - 1] = s;
    }

    /// (done, all), or None without a list.
    pub fn count(&self) -> Option<(usize, usize)> {
        let all = self.0.iter().filter(|s| **s != Step::Gone).count();
        let done = self.0.iter().filter(|s| **s == Step::Done).count();
        (all > 0).then_some((done, all))
    }

    pub fn complete(&self) -> bool {
        self.count().is_some_and(|(d, n)| d == n)
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn plan(ops: &[PlanOp]) -> Plan {
        let mut p = Plan::default();
        for o in ops {
            p.apply(o);
        }
        p
    }

    #[test]
    fn whole_lists_from_each_agent() {
        let l = json!([{"status":"completed","content":"secret"},{"status":"in_progress"},{"status":"pending"}]);
        for (tool, key) in [
            ("TodoWrite", "todos"),
            ("update_plan", "plan"),
            ("mcp__ccd_turn__update_plan", "items"),
        ] {
            let op = op_of(tool, &json!({ key: l })).expect("a list");
            assert!(!serde_json::to_string(&op).expect("json").contains("secret"));
            assert_eq!(plan(&[op]).count(), Some((1, 3)), "{tool}");
        }
        assert_eq!(op_of("Bash", &json!({"todos": []})), None);
        assert_eq!(op_of("TodoWrite", &json!({"todos": 4})), None);
        assert_eq!(plan(&[PlanOp::Set(vec![])]).count(), None);
    }

    #[test]
    fn tasks_one_at_a_time() {
        let add = op_of("TaskCreate", &json!({"subject": "x"})).expect("add");
        let upd = |id: Value, s: &str| op_of("TaskUpdate", &json!({"taskId": id, "status": s}));
        let mut p = plan(&[add.clone(), add.clone(), add.clone()]);
        assert_eq!(p.count(), Some((0, 3)));
        p.apply(&upd(json!("1"), "completed").expect("op"));
        p.apply(&upd(json!(2), "deleted").expect("op"));
        assert_eq!(p.count(), Some((1, 2)), "a deleted task is not counted");
        p.apply(&upd(json!("3"), "completed").expect("op"));
        assert!(p.complete());
        p.apply(&add);
        assert_eq!(p.count(), Some((0, 1)), "a new list after a finished one");
        p.apply(&upd(json!("4"), "completed").expect("op"));
        assert_eq!(p.count(), Some((1, 1)), "ids go on counting");
        assert_eq!(
            op_of("TaskUpdate", &json!({"taskId": "1", "subject": "y"})),
            None
        );
        // Pilox started after the agent made its list.
        assert_eq!(plan(&[PlanOp::Mark(4, Step::Done)]).count(), Some((1, 4)));
        assert_eq!(upd(json!("9999"), "completed"), None);
    }

    #[test]
    fn the_desktop_list_moves_on() {
        use Step::*;
        let t = "mcp__ccd_turn__update_plan";
        let mut p = plan(&[PlanOp::Set(vec![Active, Pending, Pending, Pending])]);
        p.apply(&op_of(t, &json!({"advance": true})).expect("advance"));
        assert_eq!(p, Plan(vec![Done, Active, Pending, Pending]));
        p.apply(&op_of(t, &json!({"done": [2, 3], "start": 4})).expect("move"));
        assert_eq!(p, Plan(vec![Done, Done, Done, Active]));
        p.apply(&PlanOp::Advance);
        assert!(p.complete());
        p.apply(&PlanOp::Advance);
        assert!(p.complete(), "nothing left to move");
        assert_eq!(op_of(t, &json!({"advance": false})), None);
        let mut q = plan(&[PlanOp::Set(vec![Active, Pending])]);
        q.apply(&op_of("mcp__ccd_turn__wrap_up", &json!({})).expect("finish"));
        assert!(q.complete());
    }

    #[test]
    fn lists_are_capped() {
        let many: Vec<Value> = (0..200).map(|_| json!({"status": "pending"})).collect();
        let op = op_of("TodoWrite", &json!({ "todos": many })).expect("list");
        assert_eq!(plan(&[op]).count(), Some((0, MAX_STEPS)));
        let mut p = Plan::default();
        for _ in 0..200 {
            p.apply(&PlanOp::Add);
        }
        assert_eq!(p.count(), Some((0, MAX_STEPS)));
    }
}
