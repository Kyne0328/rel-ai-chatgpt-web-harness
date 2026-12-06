//! The fixture picks its scope internally. Transport/task-store authorization
//! is intentionally outside this synthetic projection.
use super::ReviewFile;

static WORK: [ReviewFile; 2] = [ReviewFile::Brackets, ReviewFile::Note];
static OPERATION: [ReviewFile; 2] = [ReviewFile::Note, ReviewFile::Rename];
static ONLY_NOTE: [ReviewFile; 1] = [ReviewFile::Note];
static MIXED: [ReviewFile; 2] = [ReviewFile::Note, ReviewFile::Binary];

#[derive(Default)]
pub(super) struct ReviewScope {
    pub target: Option<ReviewFile>,
    pub task: Option<TaskScope>,
}

pub(super) struct TaskScope {
    pub paths: &'static [ReviewFile],
    pub operation: bool,
    pub mixed: &'static [ReviewFile],
    pub uncertain: bool,
}

impl ReviewScope {
    pub fn literal() -> Self {
        Self {
            target: Some(ReviewFile::Brackets),
            ..Self::default()
        }
    }

    pub fn task(literal: bool) -> Self {
        Self {
            target: literal.then_some(ReviewFile::Brackets),
            task: Some(TaskScope {
                paths: &WORK,
                operation: false,
                mixed: &[],
                uncertain: false,
            }),
        }
    }

    pub fn operation() -> Self {
        Self {
            target: None,
            task: Some(TaskScope {
                paths: &OPERATION,
                operation: true,
                mixed: &MIXED,
                uncertain: true,
            }),
        }
    }

    pub fn empty() -> Self {
        Self {
            target: None,
            task: Some(TaskScope {
                paths: &[],
                operation: false,
                mixed: &[],
                uncertain: false,
            }),
        }
    }

    pub fn denied() -> Self {
        Self {
            target: Some(ReviewFile::Brackets),
            task: Some(TaskScope {
                paths: &ONLY_NOTE,
                operation: false,
                mixed: &[],
                uncertain: false,
            }),
        }
    }

    pub fn is_allowed(&self) -> bool {
        match (self.target, &self.task) {
            (Some(file), Some(task)) => task.paths.contains(&file),
            _ => true,
        }
    }

    pub fn exact_status_paths(&self) -> &[ReviewFile] {
        if let Some(file) = &self.target {
            std::slice::from_ref(file)
        } else {
            self.task.as_ref().map_or(&[], |task| task.paths)
        }
    }

    pub fn label(&self) -> &'static str {
        match &self.task {
            Some(task) if task.operation => "operation",
            Some(_) => "task",
            None => "workspace",
        }
    }
}
