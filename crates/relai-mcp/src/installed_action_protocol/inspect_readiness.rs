//! Shared, owner-held Inspect scope and read-only diagnostics. The
//! original authenticated worker owns its indexed transaction, command
//! discovery and provider inventory. Only this owner decides readiness,
//! ordered matches and presentation; there is no command or LSP request.
use super::{
    ActionResult, InstalledAction, InstalledPreparedAction, InstalledPreparedScope, VERSION, WorkPhase
};
use crate::{frames::write_stdio_reply, live_read::LiveReadProfile, workspace};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use relai_config_domain::config::trim;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeSet,
    fs::File,
    io::{BufRead, Read, Write},
    os::unix::fs::MetadataExt,
};

const DENIED: &str = "NATIVE_INSPECT_READINESS_UNAVAILABLE";
const INVALID: &str = "INVALID_TOOL_ARGUMENTS";
const FRAME_MAX: u64 = 24 * 1024;
const WINDOW: usize = 8192;
const BATCH: usize = 64;

#[derive(Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
struct Scope {
    action:String,
    workspace:String,
    #[serde(rename="work_id")]
    work:Option<String>,
    clear_revision:Option<u64>,
    root_identity:[String;2],
    secondary_identities: Option<Vec<[String;2]>>,
    location: Option<bool>,
    symbol: Option<Vec<u16>>,
    max_depth: Option<f64>,
    path_count: Option<usize>,
    query: Option<Vec<u16>>,
    semantic: Option<super::search_semantic::Input>,
    max_results: Option<f64>,
    max_files:Option<f64>,
    // Public flag, only audit uses it to choose a cached fast path.
    #[serde(rename="refresh")]
    _refresh:Option<bool>,
}

impl LiveReadProfile {
    pub fn prepare_installed_inspect(
        self, args:Map<String,Value>, principal:&str, aliases:BTreeSet<String>
    )->Result<InstalledAction,&'static str> {
        let scope:Scope=serde_json::from_value(Value::Object(args)).map_err(|_| INVALID)?;
        let action_valid = match scope.action.as_str() {
            "semantic" => scope.location.is_none() && scope.symbol.is_none()
                && scope.secondary_identities.is_some()
                && scope.semantic.as_ref().is_some_and(|plan| plan.valid(scope.max_results)),
            "related" => scope.location.is_none() && scope.symbol.is_none()
                && scope.query.as_ref().is_some_and(|q| q.len() <= 2000)
                && scope.max_results.is_none_or(|n| (1.0..=1000.0).contains(&n))
                && scope.secondary_identities.is_some(),
            "architecture" | "audit" => scope.location.is_none() && scope.symbol.is_none()
                && scope.max_results.is_none_or(|n| (1.0..=1000.0).contains(&n))
                && scope.secondary_identities.is_some(),
            "diagnostics" => scope.location.is_none() && scope.symbol.is_none() && scope.max_results.is_none()
                && scope.secondary_identities.is_none(),
            "impact" => scope.location.is_none() && scope.path_count.is_some_and(|count| count <= 100)
                && scope.symbol.as_ref().is_none_or(|s| s.len() <= 512)
                && scope.max_depth.is_none_or(|n| (1.0..=8.0).contains(&n))
                && scope.max_results.is_none_or(|n| (1.0..=1000.0).contains(&n))
                && scope.secondary_identities.is_some(),
            "symbol" | "trace" => scope.location.is_none() && scope.symbol.as_ref().is_some_and(|s| s.len() <= 512)
                && scope.max_results.is_none_or(|n| (1.0..=1000.0).contains(&n))
                && scope.secondary_identities.is_some(),
            "hover" | "references" | "definition" | "implementation" => scope.location.is_some_and(|explicit| explicit || scope.symbol.is_some())
                && scope.symbol.as_ref().is_none_or(|s| !s.is_empty() && s.len() <= 512)
                && scope.max_results.is_none_or(|n| (1.0..=1000.0).contains(&n))
                && scope.secondary_identities.is_some(),
            _ => false,
        };
        if !action_valid || (scope.semantic.is_some() != (scope.action == "semantic"))
          || (scope.query.is_some() && scope.action != "related")
          || scope.work.as_deref().is_some_and(|id| trim(id).is_empty())
          || (scope.action != "impact" && scope.path_count.is_some())
          || scope.max_depth.is_some_and(|n| !matches!(scope.action.as_str(), "impact" | "trace") || !(1.0..=8.0).contains(&n))
          || scope.work.is_some()!=scope.clear_revision.is_some()
          || scope.max_files.is_some_and(|n| !(1.0..=20_000.0).contains(&n)) {
            return Err(INVALID);
        }
        if !relai_work::read_authority::fingerprint_valid(principal) || !aliases.contains(&scope.workspace) {
            return Err("AUTHORIZATION_DENIED");
        }
        Ok(InstalledAction::Ready(InstalledPreparedAction {
            scope:InstalledPreparedScope {
                workspace_alias:scope.workspace.clone(),work_id:scope.work.clone(),
                work_phase:WorkPhase::Host,clear_revision:scope.clear_revision
            },
            execute:Box::new(move|_,channel|self.with_verified_state(|_,_,config|{
                let selected=workspace::resolve(config,&scope.workspace).map_err(|_| DENIED)?;
                if selected.alias!=scope.workspace {return Err(DENIED);}
                // The host attests identities, never paths. Only the verified owner
                // configuration selects the roots or their source:N ordering.
                let mut roots = vec![(selected.root, &scope.root_identity)];
                if let Some(secondary) = &scope.secondary_identities {
                    let paths = selected.source_paths.as_array().ok_or(DENIED)?;
                    if paths.len() != secondary.len() + 1 { return Err(DENIED); }
                    for (source, identity) in paths[1..].iter().zip(secondary) {
                        let path = relai_config_domain::workspace_root(
                            source.as_str().ok_or(DENIED)?, "Configured source"
                        ).map_err(|_| DENIED)?;
                        roots.push((path, identity));
                    }
                }
                let files = roots.iter().map(|(path,_)| File::open(path).map_err(|_| DENIED))
                    .collect::<Result<Vec<_>,_>>()?;
                let verify=||{
                    for ((path,identity),file) in roots.iter().zip(&files) {
                        let held=file.metadata().map_err(|_| DENIED)?;
                        let now=path.metadata().map_err(|_| DENIED)?;
                        if !held.is_dir() || (held.dev(),held.ino())!=(now.dev(),now.ino())
                          || &[held.dev().to_string(),held.ino().to_string()] != *identity {
                            return Err(DENIED);
                        }
                    }
                    Ok(())
                };
                verify()?;
                channel.started()?;
                let limit = scope.max_results.unwrap_or(200.0) as usize;
                let body = match (scope.location, scope.symbol.as_deref()) {
                    (None, symbol) if scope.action == "impact" => channel.inspect_impact(
                        &scope.workspace, symbol, limit, roots.len(), scope.max_depth.unwrap_or(3.0) as usize,
                        scope.path_count.ok_or(INVALID)?
                    ),
                    (Some(explicit), symbol) => channel.inspect_location(
                        &scope.workspace, symbol, limit, roots.len(), explicit
                    ),
                    (None, Some(symbol)) if scope.action == "trace" => channel.inspect_trace(
                        &scope.workspace, symbol, limit, roots.len(), scope.max_depth.unwrap_or(3.0) as usize
                    ),
                    (None, Some(symbol)) => channel.inspect_symbol(&scope.workspace, symbol, limit, roots.len()),
                    (None, None) if scope.action == "semantic" => channel.semantic_search(
                        &scope.workspace, scope.semantic.as_ref().ok_or(INVALID)?, scope.max_results, roots.len()
                    ),
                    (None, None) if scope.action == "audit" =>
                        channel.inspect_audit(&scope.workspace, limit, roots.len()),
                    (None, None) if scope.action == "architecture" =>
                        channel.inspect_architecture(&scope.workspace, limit, roots.len()),
                    (None, None) => match scope.query.as_deref() {
                        Some(query) => channel.inspect_related(&scope.workspace,query,limit,roots.len()),
                        None => channel.inspect_readiness(&scope.workspace),
                    },
                };
                verify()?;
                body
            }))
        }))
    }
}

#[derive(Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
struct Host {
    version:u8,
    request_id:String,
    readiness:Reply,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    ordinal:u64,
    observation:Observation,
}

#[derive(Deserialize)]
#[serde(tag="kind",rename_all="camelCase",rename_all_fields="camelCase",deny_unknown_fields)]
enum Observation {
    Failed,
    Facts {
        generation:u64,
        languages:Vec<(String,u64)>,
        command_count:usize,
        warning_count:usize,
        check_counts:[usize;3],
        server_count:usize
    },
    Labels {parts:Vec<String>,split_last:bool},
    Sealed,
}

pub(super) fn run(
    input:&mut impl BufRead, output:&mut impl Write, id:&str, alias:&str,
)->ActionResult {
    run_at(input,output,id,alias,0,None)
}

pub(super) fn run_at(
    input:&mut impl BufRead, output:&mut impl Write, id:&str, alias:&str,
    mut ordinal:u64, audit_generation:Option<u64>,
)->ActionResult {
    let mut exchange=|selected:&[bool]|->Result<Observation,&'static str>{
        let frame=json!({"version":VERSION,"requestId":id,"readinessRequest":{"ordinal":ordinal,"selected":selected}});
        if !write_stdio_reply(output,&frame,true).map_err(|_| DENIED)? {return Err(DENIED);}
        let mut bytes=Vec::new();
        let n=input.by_ref().take(FRAME_MAX+1).read_until(b'\n',&mut bytes).map_err(|_| DENIED)?;
        if n as u64 > FRAME_MAX || !bytes.ends_with(b"\n") {return Err(DENIED);}
        let reply:Host=serde_json::from_slice(&bytes).map_err(|_| DENIED)?;
        if reply.version!=VERSION || reply.request_id!=id || reply.readiness.ordinal!=ordinal {
            return Err(DENIED);
        }
        ordinal=ordinal.checked_add(1).ok_or(DENIED)?;
        Ok(reply.readiness.observation)
    };
    let first=exchange(&[])?;
    if matches!(first,Observation::Failed) {
        return Ok(json!({"ok":false,"workspace":alias,"failed":true}));
    }
    let Observation::Facts {generation,languages,command_count,warning_count,
                             check_counts:[quick,standard,release],server_count}=first else {return Err(DENIED)};
    if audit_generation.is_some_and(|expected| expected != generation || server_count != 0) {return Err(DENIED);}
    if generation==0 || languages.windows(2).any(|pair| pair[0].0>=pair[1].0)
        || languages.iter().any(|(lang,n)| lang.is_empty() || *n==0) {return Err(DENIED);}
    let languages:Map<String,Value>=languages.into_iter().map(|(k,n)|(k,json!(n))).collect();

    // As in the original non-Unicode JS /i expression, ASCII letters match
    // only ASCII. Keep eight previous units for the longest nine-unit token.
    // A split surrogate, like any non-ASCII unit, cannot join adjacent words.
    let matcher=regex::bytes::Regex::new(r"(?i-u:typecheck|lint|check|analy|vet|clippy|doctor)")
        .expect("fixed readiness expression");
    let mut seen=0usize;
    let mut accepted=0usize;
    let mut selected=Vec::with_capacity(BATCH);
    let mut carry=Vec::with_capacity(WINDOW+8);
    let mut matched=false;
    loop {
        let step=exchange(&selected)?;
        selected.clear();
        if seen==command_count {
            if !matches!(step,Observation::Sealed) || !carry.is_empty() {return Err(DENIED);}
            break;
        }
        let Observation::Labels {parts,split_last}=step else {return Err(DENIED)};
        if parts.is_empty() || parts.len()>BATCH || parts.len()>command_count-seen {return Err(DENIED);}
        let last=parts.len()-1;
        let mut units=0;
        for (i,part) in parts.into_iter().enumerate(){
            let bytes=STANDARD.decode(part).map_err(|_| DENIED)?;
            units+=bytes.len()/2;
            if bytes.is_empty() || bytes.len()%2!=0 || units>WINDOW {return Err(DENIED);}
            carry.extend(bytes.chunks_exact(2).map(|p| if p[1]==0 && p[0].is_ascii() {p[0]} else {0xff}));
            matched |= matcher.is_match(&carry);
            if split_last && i==last {
                if units!=WINDOW {return Err(DENIED);}
                carry.drain(..carry.len().saturating_sub(8));
            } else {
                seen+=1;
                selected.push(matched);
                if matched { accepted+=1; }
                carry.clear();
                matched=false;
            }
        }
    }

    let next=if accepted==0 {"No dedicated language diagnostic command was detected."}
        else {"Run relai_validate checks at the appropriate level to execute diagnostics."};
    // Each count is an ordered display slot, not an independently repeatable
    // effect. The host binds exactly those slots from this generation.
    let mut body=json!({"ok":true,"workspace":alias,"action":"diagnostics","index":generation,
        "languages":languages,"diagnosticCommands":accepted,
        "validationCommands":{"quick":quick,"standard":standard,"release":release},
        "diagnosticsExecuted":false,"next":next,"languageServers":server_count,
        "intelligence":{"mode":"native","primary":"relai-native","supporting":[],
           "authority":"repository-structural","fallbackUsed":false}});
    if warning_count!=0 {body["discoveryWarnings"]=json!(warning_count);}
    Ok(body)
}


#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn facts(count: usize) -> Value {
        json!({"kind":"facts","generation":5,"languages":[["javascript",2],["json",1]],
          "commandCount":count,"warningCount":0,"checkCounts":[1,2,3],"serverCount":2})
    }

    fn encode(units: &[u16]) -> String {
        STANDARD.encode(units.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<_>>())
    }

    fn labels(names: &[&str]) -> Value {
        json!({"kind":"labels","parts":names.iter().map(|name|
             encode(&name.encode_utf16().collect::<Vec<_>>())).collect::<Vec<_>>(),"splitLast":false})
    }

    fn exercise(rows: Vec<Value>) -> (ActionResult, Vec<Value>) {
        let mut input = Vec::new();
        for (ordinal, observation) in rows.into_iter().enumerate() {
            let packet = json!({"requestId":"id","version":VERSION,
              "readiness":{"ordinal":ordinal,"observation":observation}});
            input.extend(packet.to_string().bytes());
            input.push(b'\n');
        }
        let mut output = Vec::new();
        let result = run(&mut Cursor::new(input), &mut output, "id", "sample");
        let asks: Vec<Value> = output.split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty())
            .map(|line| serde_json::from_slice::<Value>(line).unwrap())
            .enumerate().map(|(ordinal, value)| {
                assert_eq!(value["requestId"], "id");
                assert_eq!(value["version"], VERSION);
                assert_eq!(value["readinessRequest"]["ordinal"],ordinal);
                assert_eq!(value["readinessRequest"].as_object().unwrap().len(),2);
                value["readinessRequest"]["selected"].clone()
            }).collect();
        (result, asks)
    }

    #[test]
    fn discovery_order_case_sensitive_boundaries_and_no_execution() {
        let (result, asks) = exercise(vec![
            facts(8),
            labels(&["test npm run test","typeCheck npm run typeCheck","target run LINT",
              "npm:cheC\u{212a} nth","analysis sub","test vet","clippy .","doctor ."]),
            json!({"kind":"sealed"}),
        ]);
        assert_eq!(asks,[json!([]),json!([]),json!([false,true,true,false,true,true,true,true])]);
        assert_eq!(result.unwrap(), json!({
          "ok":true,"workspace":"sample","action":"diagnostics","index":5,
          "languages":{"javascript":2,"json":1},"diagnosticCommands":6,
          "validationCommands":{"quick":1,"standard":2,"release":3},
          "diagnosticsExecuted":false,"languageServers":2,
          "next":"Run relai_validate checks at the appropriate level to execute diagnostics.",
          "intelligence":{"mode":"native","primary":"relai-native","supporting":[],
            "authority":"repository-structural","fallbackUsed":false}
        }));
        let mut empty = facts(0);
        empty["warningCount"] = json!(2);
        let (result,asks) = exercise(vec![empty,json!({"kind":"sealed"})]);
        let value=result.unwrap();
        assert_eq!(asks,[json!([]),json!([])]);
        assert_eq!(value["discoveryWarnings"],2);
        assert_eq!(value["diagnosticCommands"],0);
        assert_eq!(value["next"],"No dedicated language diagnostic command was detected.");
    }

    #[test]
    fn long_labels_utf16_split_and_row_boundaries() {
        let mut full = vec![u16::from(b'x');8192];
        let mut rows = vec![facts(3)];
        for _ in 0..66 {
            rows.push(json!({"kind":"labels","parts":[encode(&full)],"splitLast":true}));
        }
        full[8187] = 0xdfff;
        full[8188..].copy_from_slice(&[b'd' as u16,b'O' as u16,b'c' as u16,b'T' as u16]);
        rows.push(json!({"kind":"labels","parts":[encode(&full)],"splitLast":true}));
        rows.push(labels(&["Or","li","nt"]));
        rows.push(json!({"kind":"sealed"}));
        let (result,asks) = exercise(rows);
        assert_eq!(result.unwrap()["diagnosticCommands"],1);
        assert_eq!(asks.last(),Some(&json!([true,false,false])));
        assert!(asks[..asks.len()-1].iter().all(|v| *v==json!([])));
    }

    #[test]
    fn incomplete_reordered_and_foreign_observations_do_not_publish() {
        let sealed=json!({"kind":"sealed"});
        let mut bad=facts(0);
        bad["languages"]=json!([["text",1],["json",2]]);
        let mut extra=facts(0);
        extra["path"]=json!("/untrusted");
        for rows in [
            vec![], vec![sealed.clone()], vec![facts(1),sealed.clone()],
            vec![facts(0),labels(&["check"]),sealed.clone()],
            vec![facts(1),labels(&["x","y"]),sealed.clone()],
            vec![facts(1),json!({"kind":"labels","parts":["AA=="],"splitLast":false}),sealed.clone()],
            vec![facts(1),json!({"kind":"labels","parts":["eAA="],"splitLast":true}),sealed.clone()],
            vec![bad,sealed.clone()], vec![extra,sealed], vec![facts(1),facts(1)],
        ] {
            assert_eq!(exercise(rows).0,Err(DENIED));
        }
        assert_eq!(exercise(vec![json!({"kind":"failed"})]).0.unwrap(),
            json!({"ok":false,"workspace":"sample","failed":true}));
    }
}
