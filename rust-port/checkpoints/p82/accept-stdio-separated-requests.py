#!/usr/bin/env python3
"""Ordinary stamped requests stay correlated across blank NDJSON separator lines."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import select
import subprocess
import tempfile
import time

TAG="d3fe775b8f61d858c6e205fba970bc4a21f43376"
NODE_SHA="8a22a371fd85aecf5411636574309f6380fbc42694aaf0651a089a8ef9c44e52"
VERSION="2026-07-28"
NODE_GUARD = """import cp from 'node:child_process';
import net from 'node:net';
import tls from 'node:tls';
import http from 'node:http';
import https from 'node:https';
import dgram from 'node:dgram';
import {syncBuiltinESMExports} from 'node:module';
const deny = () => { throw Object.assign(new Error('external effects disabled in fixture'), {code: 'ENOENT'}); };
for (const id of ['spawn', 'spawnSync', 'exec', 'execSync', 'execFile', 'execFileSync', 'fork']) cp[id] = deny;
net.Socket.prototype.connect = net.createConnection = net.connect = tls.connect =
  http.get = http.request = https.get = https.request = dgram.createSocket = globalThis.fetch = deny;
syncBuiltinESMExports();
"""
def digest(path):
    with path.open('rb') as f:
        return hashlib.file_digest(f,'sha256').hexdigest()


def probe(root, service, stock, node, granted):
    home=root/'home';home.mkdir(parents=True)
    proj=root/'fixture';proj.mkdir()
    marker=proj/'note.txt'; marker.write_bytes(b"synthetic fixture\n")
    config=root/'config.json'
    config.write_text(json.dumps({'version':7,'stateDir':str(root/'state'),
        'telemetry':{'usageReportingEnabled':False,'diagnosticsEnabled':False,'endpoint':''},
        'workspaces':{'notes':{'path':str(proj)}}})+'\n')
    config.chmod(0o600)
    env={'HOME':str(home),'XDG_CONFIG_HOME':str(home),'XDG_STATE_HOME':str(home),'TMPDIR':str(home),
         'PATH':'','LC_ALL':'C.UTF-8','REL_AI_MCP_ISOLATED':'1','REL_AI_REDUCED_BACKGROUND_WORK':'1',
         'REL_AI_MCP_DISABLE_UPDATE_CHECK':'1'}
    old_config=digest(config)
    if stock:
        guard=root/'local-only.mjs';guard.write_text(NODE_GUARD)
        env.update(REL_AI_MCP_CONFIG=str(config),NODE_NO_WARNINGS='1')
        args=[node,'--import',guard,stock/'bin/rel-ai-mcp.js']
    else:
        if granted:
            env.update(REL_AI_MCP_READ_WORKSPACE='notes',REL_AI_MCP_READ_PATHS='["note.txt"]')
        args=[service,'--stdio','--config',config]
    meta={'io.modelcontextprotocol/protocolVersion':VERSION,
          'io.modelcontextprotocol/clientInfo':{'name':'synthetic-stdio-writer','version':'1'},
          'io.modelcontextprotocol/clientCapabilities':{}}
    empty_errors=0
    ids=[]
    with tempfile.TemporaryFile() as stderr,subprocess.Popen(args,cwd=root,env=env,stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,stderr=stderr) as p:
        try:
            buf=bytearray()
            def line():
                deadline=time.monotonic()+15
                while b'\n' not in buf:
                    wait=deadline-time.monotonic()
                    assert wait>0 and select.select([p.stdout],[],[],wait)[0],"timed out before stamped response"
                    b=os.read(p.stdout.fileno(),65536)
                    assert b,"EOF before stamped response"
                    buf.extend(b)
                    assert len(buf)<=524288
                i=buf.index(10);row=json.loads(buf[:i]);del buf[:i+1];return row

            def call(identifier,separator,ending):
                req={'jsonrpc':'2.0','id':identifier,'method':'server/discover','params':{'_meta':meta}}
                p.stdin.write(separator+json.dumps(req,separators=(',',':')).encode()+ending);p.stdin.flush()
                replies=0
                while True:
                    row=line()
                    if row.get('id') is None and 'error' in row:
                        assert row=={'jsonrpc':'2.0','id':None,'error':{'code':-32700,'message':'Parse error'}},row
                        replies+=1;assert replies<=4
                    else:
                        assert row.get('id')==identifier and type(row.get('id')) is type(identifier)
                        result=row['result'];assert result['supportedVersions']==[VERSION]
                        assert result['cacheScope']=='private' and result['resultType']=='complete'
                        assert result['_meta']['io.modelcontextprotocol/serverInfo']['version']=='1.3.0'
                        ids.append(identifier)
                        return replies
            empty_errors+=call('open',b'',b'\n')
            empty_errors+=call(17,b'\n',b'\r\n')
            empty_errors+=call('next',b'\r\n \t \r\n',b'\n')
            # The string "17" must remain distinct from the numeric ID above.
            empty_errors+=call('17',b'\t\n',b'\r\n')
            malformed_received=None
            if not stock:
                # Retain the Rust error for an actual nonempty parse failure.
                # The SDK's parse diagnostics are not part of this comparison.
                p.stdin.write(b'{"jsonrpc":}\n');p.stdin.flush()
                assert line()=={'jsonrpc':'2.0','id':None,'error':{'code':-32700,'message':'Parse error'}}
                assert call('after-nonempty-error',b'',b'\n')==0
                malformed_received=True
            p.stdin.close();assert p.wait(timeout=12)==0
            assert not buf and p.stdout.read()==b''
        finally:
            if p.poll() is None:
                p.kill();p.wait()
    assert marker.read_bytes()==b"synthetic fixture\n"
    if not stock:
        assert digest(config)==old_config
    return {'ordinaryResponses':len(ids),'typedIDs':ids,'separatorParseErrors':empty_errors,'nonemptyMalformedControl':malformed_received}


def main():
    a=argparse.ArgumentParser()
    a.add_argument('service',type=Path)
    for s in ('tag','stock','node'): a.add_argument('--'+s,type=Path,required=True)
    a.add_argument('--sha256',required=True)
    a.add_argument('--prior',action='store_true')
    arg=a.parse_args()
    service=arg.service.resolve(strict=True);node=arg.node.resolve(strict=True)
    tag=arg.tag.resolve(strict=True);stock=arg.stock.resolve(strict=True)
    assert digest(service)==arg.sha256 and digest(node)==NODE_SHA
    assert subprocess.check_output(['/usr/bin/git','-C',tag,'rev-parse','HEAD'],text=True).strip()==TAG
    for name in ('bin/rel-ai-mcp.js','src/mcpServer.ts','src/server.ts','src/core/mcp-runtime.ts','src/mcp/transportFallback.ts','src/mcp/protocol.js','package-lock.json'):
        assert (stock/name).read_bytes()==subprocess.check_output(['/usr/bin/git','-C',tag,'show','HEAD:'+name])
    with tempfile.TemporaryDirectory(prefix='relai-buffered-stdio-') as temp:
        root=Path(temp);tagged=probe(root/'stock',service,stock,node,False)
        current={scope:probe(root/scope,service,None,node,grant) for scope,grant in [('noGrant',False),('exactGrant',True)]}
    print(json.dumps({'tag':TAG,'linuxServiceSha256':arg.sha256,'tagged':tagged,'candidate':current},sort_keys=True),flush=True)
    assert tagged['typedIDs']==['open',17,'next','17'] and tagged['separatorParseErrors']==0
    assert all(v['typedIDs']==[*tagged['typedIDs'],'after-nonempty-error'] and v['nonemptyMalformedControl'] is True and v['separatorParseErrors']==(4 if arg.prior else 0) for v in current.values())
    assert digest(service)==arg.sha256
if __name__=='__main__':main()
