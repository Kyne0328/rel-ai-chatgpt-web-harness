import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { setTimeout as delay } from 'node:timers/promises';
import { checkWorkspaceQueueOwnerDifferential } from './workspace-queue-owner-differential.mjs';
import { withInstalledReadFixture } from './installed-stdio-read-fixture.mjs';
import { createHttpMcpSession, postMcp } from './http-mcp.mjs';
import { getPublicToolSchemas, getToolSurfaceManifest } from '../../src/tools/schema.js';
import { startHttpTestServer, stopHttpTestServer, reserveHttpTestPort } from './http-test-server.mjs';

const sha = bytes => createHash('sha256').update(bytes).digest('hex');

export async function checkAliasQueue({ call, workspace, alias, project, transport, observeHeld }) {
  const hold = 'queue-' + transport + '-entered', release = 'queue-' + transport + '-release';
  const forbidden = 'queue-' + transport + '-cancelled-effect';
  const finished = 'queue-' + transport + '-finished';
  const file = name => path.join(project, name);
  const send = async (name, args) => {
    const reply = await call('tools/call', {name, arguments:args});
    assert(!reply.error && reply.result?.isError === false, 'public fixture operation refused');
    return reply.result.structuredContent;
  };
  const work = (scope, args) => send('relai_work', {workspace:scope, ...args});
  const begin = scope => work(scope, {action:'begin',mode:'normal',bootstrap:'none',
    title:'Installed queue fixture',objective:'Observe a bounded disposable workspace turn.',
    steps:[{id:'fixture',title:'Observe the disposable turn',status:'pending'}]});
  const exec = (scope, work_id, source) => send('relai_exec', {
    workspace:scope,work_id,executable:process.execPath,argv:['-e',source]
  });
  const result = async (scope, work_id, operationId) => {
    const row = (await work(scope,{action:'result',work_id,operationId,waitMs:0,maxResponseBytes:65536})).backgroundOperation;
    assert(row?.operationId === operationId && row.workspace === scope && row.work_id === work_id,
      'private fixture operation must retain its public ownership');
    return row;
  };
  const until = async (observe, accept, message) => {
    const deadline = performance.now() + 4_000;
    do {
      const value = await observe();
      if (accept(value)) return value;
      await delay(15);
    } while (performance.now() < deadline);
    assert.fail(message);
  };
  const first = (await begin(workspace)).work_id, second = (await begin(alias)).work_id;
  assert(/^[a-f0-9-]{36}$/.test(first) && /^[a-f0-9-]{36}$/.test(second) && first !== second);
  const program = [
    "const fs = require('node:fs');",
    "fs.writeFileSync(" + JSON.stringify(hold) + ", '', {flag:'wx',mode:0o600});",
    "const limit = process.hrtime.bigint() + 15000000000n;",
    "const timer = setInterval(() => {",
    "if (fs.existsSync(" + JSON.stringify(release) + ")) {",
    "fs.writeFileSync(" + JSON.stringify(finished) + ", '', {flag:'wx',mode:0o600});",
    "clearInterval(timer);",
    "}",
    "else if (process.hrtime.bigint() >= limit) process.exit(2);",
    "}, 15);"
  ].join('');
  let held;
  try {
    held = await exec(workspace,first,program);
    assert.equal(held.status,'running','installed Exec must return its original running receipt');
    await until(() => fs.existsSync(file(hold)), Boolean, 'finite installed fixture did not enter');
    if (observeHeld) await observeHeld({workspace,workId:first});
    const waiting = await exec(alias,second,
      "require('node:fs').writeFileSync(" + JSON.stringify(forbidden) + ", '', {flag:'wx',mode:0o600});");
    assert.equal(waiting.status,'running','cross-alias writer must not complete while the first owns the turn');
    const queued = await until(() => result(alias,second,waiting.operationId),
      row => row.status === 'running' && row.timeline?.phase === 'queued' && row.timeline.queuePosition === 1,
      'public Work Result did not witness an installed cross-alias queue slot');
    assert.equal(queued.timeline.executed,false);
    assert.equal(queued.timeline.phases.some(row => row.phase === 'admitted' || row.phase === 'running'),false);
    assert(!fs.existsSync(file(forbidden)) && !fs.existsSync(file(release)));
    const cancelled = await work(alias,{action:'cancel',work_id:second,reason:'Cancel the disposable queued turn.'});
    assert(['cancelling','cancelled'].includes(cancelled.status));
    const terminal = await until(() => result(alias,second,waiting.operationId),
      row => row.status === 'cancelled', 'queued installed request did not cancel before the held turn was released');
    assert.equal(terminal.timeline.executed,false);
    assert(!fs.existsSync(file(forbidden)) && !fs.existsSync(file(release)));
  } finally {
    // Release only this fixture's held guest, even when any witness fails.
    fs.writeFileSync(file(release),'',{flag:'wx',mode:0o600});
  }
  const completed = await until(() => result(workspace,first,held.operationId),
    row => row.status === 'completed' && row.resultAvailable,
    'the admitted installed request did not drain after its ordinary fixture release');
  assert.equal(completed.timeline?.executed,true);
  assert(fs.existsSync(file(finished)), 'the admitted guest must itself observe and finish the released turn');
  assert(!fs.existsSync(file(forbidden)), 'the revoked writer must not execute after the alias barrier reopens');
  return true;
}

function verifyRestrictedCatalog(pkg, env, workspace, forbidden, expected) {
  // The packaged SDK factory receives a genuinely limited principal in
  // process. The shipped loopback bearer only mints admin by design; this
  // check does not add an OAuth route or send a policy in public JSON.
  const source = `
    import {createMcpHandler,CLIENT_CAPABILITIES_META_KEY,CLIENT_INFO_META_KEY,PROTOCOL_VERSION_META_KEY}
      from '@modelcontextprotocol/server';
    import {createMcpServerForRequest} from './src/core/mcp-runtime.runtime.js';
    import {createConsentPolicy,CAPABILITIES} from './src/mcp/authorizationPolicy.runtime.js';
    const [workspace,forbidden] = process.argv.slice(1);
    const authInfo = {clientId:'catalog-limited-fixture',authMode:'oauth',token:'disposable',
      authorizationPolicy:createConsentPolicy({workspaces:[workspace],capabilities:[CAPABILITIES.REPOSITORY_READ]})};
    const handler = createMcpHandler(ctx => createMcpServerForRequest(ctx.authInfo,ctx.era), {legacy:'stateless'});
    const request = async (id, method, params, name = '') => {
      const version = '2026-07-28';
      const response = await handler.fetch(new Request('http://127.0.0.1/mcp',{method:'POST',headers:{
        'content-type':'application/json',accept:'application/json, text/event-stream',
        'mcp-method':method,'mcp-protocol-version':version,...(name ? {'mcp-name':name} : {})
      },body: JSON.stringify({jsonrpc:'2.0',id,method,params:{...params,_meta:{
        [PROTOCOL_VERSION_META_KEY]:version,
        [CLIENT_INFO_META_KEY]:{name:'catalog-limited-fixture',version:'1.0.0'},
        [CLIENT_CAPABILITIES_META_KEY]:{}
      }}})}), {authInfo});
      if (response.status !== 200) throw Error('restricted SDK fixture refused');
      return response.json();
    };
    try {
      const listed = await request(61,'tools/list',{});
      const denied = await request(62,'tools/call',{name:'relai_read',
        arguments:{workspace:forbidden,paths:['queue.txt'],guidanceMode:'none'}},'relai_read');
      process.stdout.write(JSON.stringify({tools:listed.result?.tools,
        deniedCode:denied.result?.structuredContent?.errorCode,denied:denied.result?.isError}));
    } finally { await handler.close(); }
  `;
  const child = spawnSync(process.execPath,['--input-type=module','--eval',source,workspace,forbidden],
    {cwd:pkg,env,timeout:10_000,encoding:'utf8',maxBuffer:256 * 1024});
  assert.equal(child.status,0,'compiled installed SDK could not serve the limited principal fixture');
  const capability = JSON.parse(child.stdout);
  assert.deepEqual(capability.tools,expected,'limited clients retain the ordinary public catalog, not extra authority');
  assert.deepEqual([capability.denied,capability.deniedCode],[true,'AUTHORIZATION_DENIED']);
}

export async function checkInstalledWorkspaceQueue(options) {
  const modules = path.join(options.install, 'node_modules');
  const pkg = path.join(modules, 'rel-ai-mcp');
  const file = path.join(pkg, 'bin/relai-native/workspace-queue/project.wasm');
  const entry = path.join(modules, '.bin', 'rel-ai-mcp');
  const bytes = fs.readFileSync(file);
  assert.equal(fs.realpathSync(file), file);
  const digest = sha(bytes);
  assert.equal(fs.readFileSync(path.join(pkg, 'src/workspaceQueueState.js'), 'utf8'),
    "import { createWorkspaceQueueState as native } from './nativeWorkspaceQueueState.js';\n"
    + "export function createWorkspaceQueueState() { return native('" + digest + "'); }\n",
  'the exact selected archive must not include the stock admission policy');
  const {createWorkspaceQueueState} = await import(pathToFileURL(path.join(pkg, 'src/workspaceQueueState.js')).href);
  checkWorkspaceQueueOwnerDifferential(createWorkspaceQueueState());
  const catalogFile = path.join(pkg,'bin/relai-native/public-tool-catalog/project.wasm');
  const catalogBytes = fs.readFileSync(catalogFile), catalogDigest = sha(catalogBytes);
  assert.equal(fs.realpathSync(catalogFile),catalogFile);
  const catalogOwner = fs.readFileSync(path.join(pkg,'src/tools/publicToolCatalog.js'),'utf8');
  assert(catalogOwner.includes("'public-tool-catalog'") && catalogOwner.includes("'" + catalogDigest + "'"));
  assert(!fs.existsSync(path.join(pkg,'src/tools/publicSchema.js')),
    'the installed catalog must not retain the stock runtime compactor');
  assert(fs.existsSync(path.join(pkg,'src/tools/schema.runtime.js'))
    && !fs.existsSync(path.join(pkg,'src/tools/schema.ts')), 'use the real independently compiled SDK schema module');
  const installedSchema = await import(pathToFileURL(path.join(pkg,'src/tools/schema.js')).href);
  const catalog = installedSchema.getPublicToolSchemas(), expectedCatalog = getPublicToolSchemas();
  assert.equal(installedSchema.getPublicToolSchemas(),catalog, 'validator schema identity must remain stable');
  assert.deepEqual(catalog,expectedCatalog,'the complete archived catalog must match the current source projection');
  assert.equal(JSON.stringify(catalog),JSON.stringify(expectedCatalog),'exact source array, key order, and values must survive');

  const verifyCatalog = (discovery, listed, http) => {
    assert.deepEqual(listed.result?.tools,expectedCatalog,
      'the ordinary SDK tools/list must preserve every ordered public schema and metadata field');
    const capabilities = discovery.result?.capabilities;
    assert(capabilities?.tools && capabilities?.resources);
    assert.equal(Boolean(capabilities.events),http);
    assert.equal(capabilities.experimental?.relai?.toolCount,catalog.length);
    assert.equal(capabilities.experimental?.relai?.toolSurfaceVersion,getToolSurfaceManifest().toolSurfaceVersion);
    assert.equal(capabilities.experimental?.relai?.compatibilityMode,'modern');
  };
  return withInstalledReadFixture(options, 'workspace-queue', async ({ workspace, project, open, home, state, config }) => {
    const token = 'workspace-queue-test-credential';
    const alias = workspace + '-alias';
    const configured = JSON.parse(fs.readFileSync(config,'utf8'));
    configured.workspaces[alias] = configured.workspaces[workspace];
    fs.writeFileSync(config,JSON.stringify(configured),{mode:0o600});
    const params = {name:'relai_read', arguments:{workspace,paths:['queue.txt'],guidanceMode:'none'}};
    const invalid = {name:'relai_process',arguments:{action:'read',workspace,processId:[false]}};
    const verifyInvalid = reply => {
      assert.equal(reply.error,undefined);
      assert.equal(reply.result?.isError,true,'the existing SDK must reject a non-string retained process ID');
      assert.equal(reply.result?.structuredContent,undefined,'validation must run before the tool body');
      assert.match(reply.result?.content?.[0]?.text ?? '',/processId/i);
    };
    const text = 'workspace-queue fixture\n';
    fs.writeFileSync(path.join(project, 'queue.txt'), text, { mode:0o600, flag:'wx' });
    const stdio = open();
    verifyCatalog(await stdio.call('server/discover'),await stdio.call('tools/list'),false);
    verifyInvalid(await stdio.call('tools/call',invalid));
    assert.deepEqual(stdio.launches,[],'invalid catalog arguments must not dispatch an executable');
    const direct = await stdio.call('tools/call', params);
    assert.equal(direct.result?.structuredContent?.items?.[0]?.content, text);
    assert.equal(direct.result?.structuredContent?.timeline?.executed, true);
    assert.deepEqual(stdio.launches, [true]);
    const stdioAliasQueue = await checkAliasQueue({call:stdio.call,workspace,alias,project,transport:'stdio'});
    await stdio.drain();

    const server = await startHttpTestServer({root:pkg, configPath:config, stateDir:state, token,
      port:await reserveHttpTestPort(), env:{HOME:home,TMPDIR:home,PATH:path.dirname(process.execPath)
        + ':/usr/bin:/bin',REL_AI_MCP_ISOLATED:'0',REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'}});
    let httpAliasQueue;
    try {
      const session = await createHttpMcpSession(server.base, {token});
      const listing = await session.request('tools/list');
      assert.equal(listing.response.status,200);
      verifyCatalog(session.discovery.body,listing.body,true);
      for (const credential of ['', 'wrong-catalog-fixture-token']) {
        const denied = await postMcp(server.base,{id:55,method:'tools/list',token:credential});
        assert.equal(denied.response.status,401);
        assert.equal(denied.body?.result,undefined);
      }
      const malformed = await session.request('tools/call',invalid);
      assert.equal(malformed.response.status,200);
      verifyInvalid(malformed.body);
      const {response, body} = await session.request('tools/call', params);
      assert.equal(response.status, 200);
      assert.equal(body.result?.structuredContent?.items?.[0]?.content, text);
      assert.equal(body.result?.structuredContent?.timeline?.executed, true);
      httpAliasQueue = await checkAliasQueue({workspace,alias,project,transport:'http',call:async (method, params) => {
        const reply = await session.request(method, params);
        assert.equal(reply.response.status,200);
        return reply.body;
      }});
    } finally {
      await stopHttpTestServer(server.child);
    }

    // Fresh transports must refuse missing or altered ownership before any
    // tool request, not enter the removed JS scheduler or start listening.
    const env = {HOME:home, TMPDIR:home, PATH:path.dirname(process.execPath) + ':/usr/bin:/bin', LC_ALL:'C',
      REL_AI_MCP_CONFIG:config, REL_AI_MCP_STATE_DIR:state, REL_AI_MCP_TOKEN:token,
      REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
    verifyRestrictedCatalog(pkg,env,workspace,alias,expectedCatalog);

    const port = await reserveHttpTestPort();
    const refused = message => {
      for (const [program, args] of [[entry, []], [process.execPath,
        [path.join(pkg, 'bin/rel-ai-mcp-http.js'), '--host', '127.0.0.1', '--port', String(port), '--no-profile-write']]]) {
        const result = spawnSync(program, args, {cwd:home, timeout:6000, encoding:'utf8', maxBuffer:256 * 1024,
          env});
        assert.equal(result.status, 1, 'a changed installed queue owner must not start either transport');
        assert.match(result.stderr,message);
        assert(!result.stderr.includes('HTTP server listening on http://'));
      }
    };
    for (const [asset, original, message] of [
      [file,bytes,/Installed workspace queue owner unavailable/],
      [catalogFile,catalogBytes,/Installed public tool catalog unavailable/]
    ]) {
      const withheld = asset + '.withheld';
      fs.renameSync(asset, withheld);
      try {
        refused(message);
        // An otherwise valid custom section changes the digest without
        // changing the ABI. This must fail the same startup check.
        fs.writeFileSync(asset, Buffer.concat([original, Buffer.from([0, 1, 0])]), {flag:'wx',mode:0o600});
        try { refused(message); } finally { fs.unlinkSync(asset); }
      } finally {
        fs.renameSync(withheld, asset);
      }
      assert.equal(sha(fs.readFileSync(asset)),sha(original));
    }
    return {owner:'rust-wasm', sha256:digest, differential:true, stdio:true, authenticatedHttp:true,
      stdioAliasQueue,httpAliasQueue,missingRefused:true,changedRefused:true,
      publicToolCatalog:{owner:'rust-wasm',sha256:catalogDigest,tools:catalog.length,knownSchemaIdentity:true,
        exactToolsListStdio:true,exactAuthenticatedToolsListHttp:true,unauthenticatedRefused:true,
        capabilitiesUnchanged:true,restrictedFactoryScopePreserved:true,sdkValidationPreserved:true,
        missingRefused:true,changedRefused:true}};
  });
}
