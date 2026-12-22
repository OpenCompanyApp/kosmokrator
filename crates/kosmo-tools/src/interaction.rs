use async_trait::async_trait;
use kosmo_agent::{
    Action, AgentEvent, Finish, GoalStatus, Question, QuestionOption, Task, TaskStatus, Tool, ToolContext, ToolError,
    ToolOutput, parse_arguments,
};
use kosmo_llm::ToolSpec;
use serde::Deserialize;
use serde_json::{Value, json};

/// Lets the agent ask the user something and wait for the answer.
pub struct AskUser;

#[async_trait]
impl Tool for AskUser {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "ask_user".to_owned(),
            description: "Asks the user one question and waits for the answer. Use it for decisions that are theirs \
                          and that you can't settle from the request or the project; otherwise choose what is sensible \
                          and mention it at the end. The user can always write their own answer."
                .to_owned(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "question": {"type": "string", "description": "The question, understandable on its own"},
                    "options": {
                        "type": "array", "maxItems": 8,
                        "description": "Answers to choose from, the one you recommend first",
                        "items": {
                            "type": "object",
                            "properties": {
                                "label": {"type": "string", "description": "A few words"},
                                "description": {"type": "string", "description": "What it means"},
                            },
                            "required": ["label"],
                            "additionalProperties": false,
                        },
                    },
                    "multiple": {"type": "boolean", "description": "Whether several options can be chosen"},
                },
                "required": ["question"],
                "additionalProperties": false,
            }),
        }
    }

    fn actions(&self, arguments: &Value, _: &ToolContext) -> Result<Vec<Action>, ToolError> {
        let question = question(arguments)?;
        if question.text.trim().is_empty() {
            return Err("The question is empty.".into());
        }
        Ok(Vec::new())
    }

    async fn run(&self, arguments: Value, context: &ToolContext) -> Result<ToolOutput, ToolError> {
        match context.ask(question(&arguments)?).await {
            Some(answer) => Ok(format!("The user answered: {}", answer.0).into()),
            None => Ok("The user gave no answer. Go on with what is most sensible, or stop if you can't.".into()),
        }
    }
}

fn question(arguments: &Value) -> Result<Question, ToolError> {
    #[derive(Deserialize)]
    struct Arguments {
        question: String,
        #[serde(default)]
        options: Vec<QuestionOption>,
        #[serde(default)]
        multiple: bool,
    }
    let Arguments { question, options, multiple } = parse_arguments(arguments)?;
    Ok(Question { text: question, options, multiple })
}

/// The agent's plan, which the user can follow.
pub struct Tasks;

#[derive(Deserialize)]
struct TaskList {
    tasks: Vec<Task>,
}

#[async_trait]
impl Tool for Tasks {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "tasks".to_owned(),
            description:
                "Shows the user a list of the steps of longer work, and where you are. Send the complete list \
                          every time; it replaces the previous one. Set a step to in_progress when you start it and \
                          to completed as soon as it really is done. Not needed for work of one or two steps."
                    .to_owned(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "tasks": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "title": {"type": "string", "description": "What to do, in a few words"},
                                "status": {
                                    "type": "string",
                                    "enum": ["pending", "in_progress", "completed", "cancelled"],
                                },
                            },
                            "required": ["title", "status"],
                            "additionalProperties": false,
                        },
                    },
                },
                "required": ["tasks"],
                "additionalProperties": false,
            }),
        }
    }

    fn actions(&self, arguments: &Value, _: &ToolContext) -> Result<Vec<Action>, ToolError> {
        parse_arguments::<TaskList>(arguments).map(|_| Vec::new())
    }

    async fn run(&self, arguments: Value, context: &ToolContext) -> Result<ToolOutput, ToolError> {
        let TaskList { tasks } = parse_arguments(&arguments)?;
        let open =
            tasks.iter().filter(|task| matches!(task.status, TaskStatus::Pending | TaskStatus::InProgress)).count();
        let total = tasks.len();
        context.emit(AgentEvent::TasksChanged { tasks });
        Ok(format!("Saved: {open} of {total} still to do.").into())
    }
}

/// Says that the goal the user set is reached, or can't be.
pub struct GoalUpdate;

#[derive(Deserialize)]
struct Update {
    status: Ending,
    reason: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Ending {
    Reached,
    Blocked,
}

#[async_trait]
impl Tool for GoalUpdate {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "goal_update".to_owned(),
            description: "Ends the work towards a goal that the user set with /goal. Only for such a goal: when it is \
                          reached and you have proof, or when you can't go on without the user."
                .to_owned(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "status": {"type": "string", "enum": ["reached", "blocked"]},
                    "reason": {"type": "string", "description": "The proof, or what you need"},
                },
                "required": ["status", "reason"],
                "additionalProperties": false,
            }),
        }
    }

    fn actions(&self, arguments: &Value, _: &ToolContext) -> Result<Vec<Action>, ToolError> {
        let update: Update = parse_arguments(arguments)?;
        if update.reason.trim().is_empty() {
            return Err("Say how you know, or what you need.".into());
        }
        Ok(Vec::new())
    }

    async fn run(&self, arguments: Value, _: &ToolContext) -> Result<ToolOutput, ToolError> {
        let update: Update = parse_arguments(&arguments)?;
        let status = match update.status {
            Ending::Reached => GoalStatus::Reached,
            Ending::Blocked => GoalStatus::Blocked,
        };
        let text = "Noted. Now tell the user in a few lines how it went.".to_owned();
        Ok(ToolOutput { text, finish: Some(Finish::Goal(status)), ..Default::default() })
    }
}
