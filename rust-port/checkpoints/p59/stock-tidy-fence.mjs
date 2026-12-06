import { mkdtempSync, mkdirSync, writeFileSync, readFileSync, existsSync, rmSync, statSync, readdirSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { join,resolve } from "node:path";
import { tmpdir } from "node:os";
import { pathToFileURL } from "node:url";
import assert from "node:assert/strict";
import {createHash} from "node:crypto";
const stock=resolve(process.argv[2]),tmp=mkdtempSync(join(tmpdir(),"relai-stock-tidy-fence-"));
const git="/usr/bin/git",state=join(tmp,"state"),repo=join(tmp,"repo"),empty=join(tmp,"template"),alias="fixture";
for(const d of [repo,empty,join(tmp,"home")]) mkdirSync(d,{mode:0o700});
Object.assign(process.env,{HOME:join(tmp,"home"),REL_AI_MCP_STATE_DIR:state,GIT_CONFIG_NOSYSTEM:"1",GIT_CONFIG_GLOBAL:"/dev/null",GIT_OPTIONAL_LOCKS:"0",GIT_ALLOW_PROTOCOL:"",GIT_TERMINAL_PROMPT:"0",PATH:"/usr/bin:/bin"});
function snap(d){return readdirSync(d,{withFileTypes:true}).sort((a,b)=>a.name.localeCompare(b.name)).map(e=>{let p=join(d,e.name);return [e.name,e.isDirectory()?snap(p):createHash("sha256").update(readFileSync(p)).digest("hex")];});}
try{
 execFileSync(git,["init","-q","--initial-branch=fixture","--template="+empty,repo],{stdio:"pipe",cwd:tmp});
 writeFileSync(join(repo,"user-untracked.txt"),"synthetic unrelated file\n",{mode:0o600});
 const before=snap(repo),ws={alias,path:repo},cfg={stateDir:state,workspaces:{fixture:{path:repo,commands:{}}}};
 const {workspaceTidyPlan}=await import(pathToFileURL(join(stock,"src/bridge/tidy.js")));
 const expected={ok:false,workspace:alias,operation:"workspaceTidyPlan",mode:"session_untracked",candidateCount:0,candidates:[],skipped:[],reason:"no_session_baseline",message:"Task integrity is unavailable, so exclusive ownership of untracked files could not be verified."};
 for(const args of [{},{work_id:"unknown-fixture",mode:"session_untracked",maxCandidates:1}])assert.deepEqual(await workspaceTidyPlan(ws,cfg,args),expected);
 assert.deepEqual(snap(repo),before);assert.equal(existsSync(join(state,"workspace-tidy")),false);
 console.log(JSON.stringify({stockPlannerCalls:2,stockReason:expected.reason,candidateCount:0,privatePlanCreated:false,generatedGitTreeUnchanged:true}));
}finally{rmSync(tmp,{recursive:true,force:true});}
