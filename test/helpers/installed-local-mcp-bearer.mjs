// Exercise the actual installed HTTP launcher; no tool, listener or credential
// resolver is substituted to measure the selected owner.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash, randomBytes } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { postMcp } from './http-mcp.mjs';
import { localHttpFetch, reserveHttpTestPort, startHttpTestServer, stopHttpTestServer } from './http-test-server.mjs';

const sha = bytes => createHash('sha256').update(bytes).digest('hex');

export async function checkInstalledLocalMcpBearer({packageRoot, root}) {
  const asset = path.join(packageRoot,'bin/relai-native/local-mcp-bearer/project.wasm');
  const original = fs.readFileSync(asset), digest = sha(original);
  assert.equal(fs.realpathSync(asset),asset);
  const owner = path.join(packageRoot,'src/http/configuredLocalBearerOwner.js');
  const sourceOwner = fs.readFileSync(new URL('../../src/http/configuredLocalBearerOwner.js',import.meta.url),'utf8');
  assert.equal(fs.readFileSync(owner,'utf8'),sourceOwner.replace(
    'const LOCAL_MCP_BEARER_SHA256 = null;', "const LOCAL_MCP_BEARER_SHA256 = '" + digest + "';"));
  const {PACKAGED_CONFIGURED_LOCAL_BEARER,createConfiguredLocalBearerVerifier} = await import(pathToFileURL(owner).href);
  assert.equal(PACKAGED_CONFIGURED_LOCAL_BEARER,true);
  const {mcpAuthorization} = await import(pathToFileURL(path.join(packageRoot,'src/http/mcpAuth.runtime.js')).href);
  const token = randomBytes(32).toString('base64url');
  const longToken = token.repeat(301);
  const admit = createConfiguredLocalBearerVerifier(' ' + longToken + ' ');
  assert.equal(admit(' Bearer ' + longToken + ' '),'local_admin');
  assert.equal(admit('bearer ' + longToken),null);
  assert.equal(admit('Bearer ' + longToken.slice(0,-1) + (longToken.endsWith('Q') ? 'q' : 'Q')),null);
  assert.equal(admit('Bearer ' + longToken),'local_admin');
  const req = {headers:{authorization:'Bearer ' + token}};
  const stock = mcpAuthorization(req,{token,allowNoAuth:false});
  assert.equal(stock.authMode,'static_bearer');
  assert.equal(stock.authInfo.clientId,'secure-tunnel');
  assert.equal(stock.authInfo.authorizationPolicy.kind,'local_admin');
  const selected = createConfiguredLocalBearerVerifier(token);
  const options = {token:'unmatched-stock-fixture',allowNoAuth:false,
    getTunnelIds:()=>assert.fail('one configured local owner must not consult a second authority')};
  assert.deepEqual(mcpAuthorization(req,{...options,admitConfiguredBearer:selected}),stock);
  assert.equal(mcpAuthorization(req,{...options,token,admitConfiguredBearer:()=>null}),null);
  assert.throws(()=>mcpAuthorization(req,{...options,token,admitConfiguredBearer:()=>{
    throw new Error('bounded fixture owner failure');
  }}),/bounded fixture owner failure/);

  const home = fs.mkdtempSync(path.join(root,'installed-local-bearer-'));
  try {
    const state = path.join(home,'state'), config = path.join(home,'config.json');
    fs.mkdirSync(state,{mode:0o700});
    fs.writeFileSync(config, JSON.stringify({version:7,stateDir:state,workspaces:{},
      telemetry:{usageReportingEnabled:false,diagnosticsEnabled:false,endpoint:''}}),{mode:0o600});
    const env = {HOME:home,TMPDIR:home,PATH:path.dirname(process.execPath) + ':/usr/bin:/bin',LC_ALL:'C',
      REL_AI_MCP_CONFIG:config,REL_AI_MCP_STATE_DIR:state,REL_AI_MCP_TOKEN:token,REL_AI_MCP_ISOLATED:'0',
      REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
    const port = await reserveHttpTestPort();
    const server = await startHttpTestServer({root:packageRoot,configPath:config,stateDir:state,token,port,env});
    try {
      const discovery = await postMcp(server.base,{id:71,method:'server/discover',token});
      assert.equal(discovery.response.status,200);
      assert(discovery.body?.result?.capabilities?.tools);
      for (const [credential,extra,status] of [
        ['',{},401],
        ['unmatched-fixture',{},401],
        ['unmatched-fixture',{origin:'https://fixture.invalid'},401],
        [token,{origin:'https://fixture.invalid'},403],
        ['unmatched-fixture',{host:'fixture.invalid'},401],
        [token,{host:'fixture.invalid'},403],
        [token,{'content-type':'text/plain'},415],
        [token,{authorization:'bearer ' + token},401]
      ]) {
        const reply = await postMcp(server.base,{id:72,method:'server/discover',token:credential,extraHeaders:extra});
        assert.equal(reply.response.status,status);
        assert.equal(reply.body?.result,undefined);
      }
      const protectedCall = {name:'relai_read',arguments:{paths:false}};
      const deniedTool = await postMcp(server.base,{id:73,method:'tools/call',params:protectedCall,
        name:'relai_read',token:'unmatched-fixture'});
      assert.equal(deniedTool.response.status,401);
      assert.equal(deniedTool.body?.result,undefined);
      const admittedTool = await postMcp(server.base,{id:74,method:'tools/call',params:protectedCall,
        name:'relai_read',token});
      assert.equal(admittedTool.response.status,200);
      assert.equal(admittedTool.body?.result?.isError,true);
      const validation = admittedTool.body?.result?.structuredContent;
      assert.equal(validation?.errorCode,'INVALID_TOOL_ARGUMENTS');
      assert.deepEqual(validation.validation.issues.map(issue => issue.field),['paths']);
      assert(!validation.items && !validation.timeline?.executed,
        'authenticated malformed arguments still run existing validation before any tool effect');
      for (const method of ['GET','DELETE']) {
        const denied = await localHttpFetch(server.base + '/mcp',{method});
        const matched = await localHttpFetch(server.base + '/mcp',{method,headers:{authorization:'Bearer ' + token}});
        assert.equal(denied.status,401);
        assert.equal(matched.status,405);
        assert.equal(matched.headers.get('allow'),'POST');
      }
    } finally {
      await stopHttpTestServer(server.child);
    }
    const refuse = () => {
      // Built-in host default, ordinary configured bearer; no test selector.
      const child = spawnSync(process.execPath,[path.join(packageRoot,'bin/rel-ai-mcp-http.js'),
        '--port',String(port),'--no-profile-write'],{cwd:home,timeout:6000,env,encoding:'utf8',maxBuffer:64 * 1024});
      assert.equal(child.status,1,'withheld local bearer must fail before listening');
      assert(child.stderr.includes('Installed local MCP bearer owner unavailable.'));
      assert(!child.stderr.includes('HTTP server listening') && !child.stderr.includes(token) && !child.stdout.includes(token));
    };
    const withheld = asset + '.withheld';
    fs.renameSync(asset,withheld);
    try {
      refuse();
      // The exact same valid ABI plus an inert altered custom section cannot
      // initialize with the original sealed digest.
      fs.writeFileSync(asset,Buffer.concat([original,Buffer.from([0,1,0])]),{flag:'wx',mode:0o600});
      try { refuse(); } finally { fs.unlinkSync(asset); }
    } finally {
      fs.renameSync(withheld,asset);
    }
    assert.equal(sha(fs.readFileSync(asset)),digest);
    return {owner:'rust-wasm',sha256:digest,localHttpDiscovery:true,stableAdminShape:true,
      malformedAndWrongRefused:true,protectedToolAdmissionPrecedesValidation:true,
      hostAdapterAndMethodOrderRetained:true,missingRefused:true,
      changedRefused:true,selectedDoesNotFallback:true};
  } finally {
    fs.rmSync(home,{recursive:true,force:true});
  }
}
