//! Rank opaque Work episode ordinals and locally observed skills. The host
//! supplies measured JSON lengths and term counts for its retained records;
//! neither their contents nor the query can grant filesystem access.
use super::FAILED;
use serde::Deserialize;
use serde_json::{Map, Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Supplemental {
    pub(super) summary: bool,
    pub(super) cached: bool,
    terms: Vec<String>,
    budget: usize,
    related: Vec<Metric>,
    conversation: Vec<Metric>,
    cross: Vec<Metric>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Metric {
    bytes: usize,
    matches: usize,
    confidence: f64,
    strong: bool,
}

struct Candidate {
    source: &'static str,
    value: Value,
    bytes: usize,
    reserved: bool,
    score: f64,
}

impl Candidate {
    fn new(source: &'static str, value: Value, metric: &Metric) -> Self {
        let priority = match source {
            "suggestedSkills" => 6.0,
            "conversationContinuity" => 4.5,
            "relatedTasks" => 4.0,
            _ => 2.0,
        };
        let confidence = metric.confidence.clamp(0.0, 1.0);
        let reserved = source == "relatedTasks" && (metric.strong || confidence >= 0.8);
        let score = priority + metric.matches as f64 * 0.8 + confidence * 0.5
            - ((metric.bytes as f64 + 8.0) / 8192.0).min(0.75);
        Self {
            source,
            value,
            bytes: metric.bytes,
            reserved,
            score,
        }
    }
}

fn episodes<'a>(source: &'static str, rows: &'a [Metric]) -> impl Iterator<Item = Candidate> + 'a {
    rows.iter()
        .enumerate()
        .map(move |(index, metric)| Candidate::new(source, json!(index), metric))
}

// Stable ties retain original source/row order. Keep first-admitted group
// order between passes; serializing into a sorted JSON map would lose it.
fn rank(mut candidates: Vec<Candidate>, budget: usize) -> Vec<Vec<Candidate>> {
    candidates.sort_by(|a, b| {
        b.reserved
            .cmp(&a.reserved)
            .then_with(|| b.score.total_cmp(&a.score))
    });
    let mut groups: Vec<Vec<Candidate>> = Vec::new();
    let mut size = 2; // {}
    for row in candidates {
        if row.bytes > budget {
            continue;
        }
        if let Some(group) = groups
            .iter_mut()
            .find(|group| group[0].source == row.source)
        {
            let next = size + 1 + row.bytes;
            if next <= budget {
                size = next;
                group.push(row);
            }
        } else {
            let next = size + usize::from(!groups.is_empty()) + row.source.len() + 5 + row.bytes; // "key":[]
            if next <= budget {
                size = next;
                groups.push(vec![row]);
            }
        }
    }
    groups
}

impl Supplemental {
    pub(super) fn select(&self, skills: &Value) -> Result<Map<String, Value>, &'static str> {
        if !(1024..=16384).contains(&self.budget)
            || self.related.len() > 3
            || self.conversation.len() > 4
            || self.cross.len() > 3
            || self.terms.iter().any(|s| {
                s.is_empty()
                    || !s
                        .bytes()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
            })
        {
            return Err(FAILED);
        }
        let continuity = episodes("conversationContinuity", &self.conversation)
            .chain(episodes("crossWorkspaceTasks", &self.cross))
            .collect();
        let mut candidates = self.suggestions(skills)?;
        candidates.extend(episodes("relatedTasks", &self.related));
        candidates.extend(rank(continuity, self.budget).into_iter().flatten());
        Ok(rank(candidates, self.budget)
            .into_iter()
            .map(|group| {
                (
                    group[0].source.to_owned(),
                    Value::Array(group.into_iter().map(|row| row.value).collect()),
                )
            })
            .collect())
    }

    fn matching(&self, value: &str) -> Vec<&str> {
        if self.terms.is_empty() {
            return Vec::new();
        }
        let lower = value.to_lowercase();
        let tokens: Vec<_> = lower
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter_map(normalize)
            .collect();
        self.terms
            .iter()
            .map(String::as_str)
            .filter(|term| {
                tokens.iter().any(|token| {
                    *token == *term
                        || (token.len().min(term.len()) >= 4
                            && (token.starts_with(term) || term.starts_with(token)))
                })
            })
            .collect()
    }

    fn suggestions(&self, skills: &Value) -> Result<Vec<Candidate>, &'static str> {
        let mut candidates = Vec::new();
        for skill in skills.as_array().into_iter().flatten() {
            let text = |field: &str| {
                relai_config_domain::config::trim(skill[field].as_str().unwrap_or_default())
            };
            let name = text("name");
            if name.is_empty() {
                continue;
            }
            let matched = self.matching(name);
            let description = &skill["description"];
            let words = self.matching(
                description
                    .as_str()
                    .or_else(|| description["prefix"].as_str())
                    .unwrap_or_default(),
            );
            let direct = matched.len() >= 2;
            let specific = |term: &&str| {
                !matches!(
                    *term,
                    "agent"
                        | "capability"
                        | "discover"
                        | "discovery"
                        | "exist"
                        | "functionality"
                        | "general"
                        | "guidance"
                        | "helper"
                        | "optimize"
                        | "plan"
                        | "skill"
                        | "tool"
                        | "user"
                )
            };
            let names: Vec<_> = matched.iter().copied().filter(specific).collect();
            let descriptions: Vec<_> = words.iter().copied().filter(specific).collect();
            if names.is_empty() && descriptions.len() < 2 && !direct {
                continue;
            }
            let score = 16 * names.len()
                + 6 * descriptions.len()
                + 8 * usize::from(direct)
                + usize::from(skill["source"] == "project");
            let mut reason = names;
            for term in descriptions {
                if !reason.contains(&term) {
                    reason.push(term);
                }
            }
            if reason.is_empty() {
                reason = matched;
            }
            reason.truncate(3);
            let mut value =
                json!({"name":name,"reason":format!("Matches task terms: {}",reason.join(", "))});
            for key in ["source", "path"] {
                if !text(key).is_empty() {
                    value[key] = json!(text(key));
                }
            }
            candidates.push((score, value));
        }
        candidates.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        candidates
            .into_iter()
            .take(3)
            .map(|(_, value)| {
                let serialized = serde_json::to_string(&value).map_err(|_| FAILED)?;
                let metric = Metric {
                    bytes: serialized.len(),
                    matches: self.matching(&serialized).len(),
                    confidence: 0.0,
                    strong: false,
                };
                Ok(Candidate::new("suggestedSkills", value, &metric))
            })
            .collect()
    }
}

// The shared Work producer has already normalized and deduplicated the
// query. Match skill names/metadata against the same stock relevance tokens.
fn normalize(word: &str) -> Option<&str> {
    let token = if word.len() > 6 && word.ends_with("ing") {
        &word[..word.len() - 3]
    } else if word.len() > 5 && (word.ends_with("ed") || word.ends_with("es")) {
        &word[..word.len() - 2]
    } else if word.len() > 4 && word.ends_with('s') {
        &word[..word.len() - 1]
    } else {
        word
    };
    if (token.len() < 3 && !matches!(token, "ci" | "ui" | "ux"))
        || matches!(
            token,
            "about"
                | "after"
                | "again"
                | "against"
                | "also"
                | "and"
                | "been"
                | "before"
                | "being"
                | "between"
                | "code"
                | "current"
                | "does"
                | "for"
                | "from"
                | "have"
                | "implement"
                | "improve"
                | "into"
                | "keep"
                | "make"
                | "only"
                | "project"
                | "relai"
                | "should"
                | "task"
                | "that"
                | "the"
                | "their"
                | "then"
                | "this"
                | "using"
                | "what"
                | "when"
                | "where"
                | "which"
                | "with"
                | "without"
                | "work"
                | "would"
        )
    {
        None
    } else {
        Some(token)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prioritizes_strong_records_and_charges_exact_json_bytes() {
        let row = |source, bytes, strong| {
            Candidate::new(
                source,
                json!(0),
                &Metric {
                    bytes,
                    matches: 1,
                    confidence: 0.0,
                    strong,
                },
            )
        };
        let limit = r#"{"relatedTasks":[{}]}"#.len();
        assert!(rank(vec![row("relatedTasks", 2, true)], limit - 1).is_empty());
        let groups = rank(
            vec![
                row("suggestedSkills", 2, false),
                row("relatedTasks", 2, true),
            ],
            limit,
        );
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0][0].source, "relatedTasks");
    }
    #[test]
    fn skill_specificity_and_stable_project_preference() {
        let extra:Supplemental=serde_json::from_value(json!({"summary":false,"cached":false,
            "terms":["database","migration","skill"],"budget":4096,"related":[],"cross":[],"conversation":[]})).unwrap();
        let skills = json!([
                {"name":"skill","source":"project","description":"Migration"},
                {"name":"database-migrations","source":"user"},
                {"name":"database-migrations","source":"project"}
        ]);
        let suggested = extra.suggestions(&skills).unwrap();
        assert_eq!(suggested[0].value["source"], "project");
        // The second, group-wide rank breaks this new score tie on
        // measured size. Preserve the shorter source's byte advantage.
        let result = extra.select(&skills).unwrap();
        let rows = result["suggestedSkills"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["source"], "user");
        assert_eq!(rows[0]["reason"], "Matches task terms: database, migration");
    }
}
