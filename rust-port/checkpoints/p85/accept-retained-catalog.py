#!/usr/bin/env python3
"""Compare positive display metadata for implemented read-only tool families."""
import argparse,copy,hashlib,json,pathlib,subprocess,tempfile
D=pathlib.Path(__file__).resolve().parent; P=D.parent; M=P.parent/'relai-rust-migration'
parser=argparse.ArgumentParser(description=__doc__)
for k in ('tag','stock','node','prior','candidate'):parser.add_argument('--'+k,type=pathlib.Path)
parser.add_argument('--prior-sha256')
parser.add_argument('--candidate-sha256')
parser.add_argument('service',nargs='?',type=pathlib.Path,help='candidate (legacy local invocation)')
parser.add_argument('sha256',nargs='?',help='candidate SHA-256 (legacy local invocation)')
a=parser.parse_args()
tag=(a.tag or M/'baseline-1.3.0').resolve(strict=True)
stock=(a.stock or M/'baseline-run').resolve(strict=True)
node=(a.node or M/'.toolchain/node-v26.8.2-linux-x64/bin/node').resolve(strict=True)
prior=(a.prior or P/'p37-linked/relai-service').resolve(strict=True)
assert not ((a.candidate or a.candidate_sha256) and (a.service or a.sha256))
assert a.prior is None or a.prior_sha256
pin=a.prior_sha256 or (P/'p37-linked/SERVICE.sha256').read_text().strip()
selected=a.service or a.candidate
expected=a.sha256 or a.candidate_sha256
assert (selected is None)==(expected is None)
candidate=selected.resolve(strict=True) if selected is not None else None
commit='d3fe775b8f61d858c6e205fba970bc4a21f43376'
assert subprocess.check_output(['/usr/bin/git','-C',tag,'rev-parse','HEAD'],text=True).strip()==commit
assert subprocess.check_output([node,'--version'],text=True).strip()=='v26.8.2'
for f in ['bin/rel-ai-mcp.js','src/server.ts','src/core/mcp-runtime.ts','src/mcpServer.ts','src/tools/schema.ts','src/mcp/transportFallback.ts','package-lock.json']:
    assert subprocess.check_output(['/usr/bin/git','-C',tag,'show','HEAD:'+f])==(stock/f).read_bytes(),f
PORTABLE=('relai_inspect','relai_read','relai_search','relai_snapshot')
meta={'io.modelcontextprotocol/protocolVersion':'2026-07-28',
      'io.modelcontextprotocol/clientInfo':{'name':'p38-readonly-metadata','version':'1'},
      'io.modelcontextprotocol/clientCapabilities':{}}
requests=[
    {'jsonrpc':'2.0','id':'catalog','method':'tools/list','params':{'_meta':meta}},
    {'jsonrpc':'2.0','id':'cursor','method':'tools/list','params':{'_meta':meta,'cursor':'synthetic-order-check'}},
    {'jsonrpc':'2.0','id':'discovery','method':'server/discover','params':{'_meta':meta}},
    {'jsonrpc':'2.0','id':'resources','method':'resources/list','params':{'_meta':meta}},
]
def sha(p):
    with p.open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
assert sha(prior)==pin
if candidate:assert sha(candidate)==expected
def run(binary,is_stock,grant):
    with tempfile.TemporaryDirectory(prefix='relai-p38-readonly-catalog-') as raw:
        home=pathlib.Path(raw); cfg=home/'config.json'; tree=home/'project'; tree.mkdir(mode=0o700)
        (tree/'sample.txt').write_text('local fixture\n')
        (tree/'lib.rs').write_text('pub fn fixture() {}\n')
        (tree/'Cargo.toml').write_text('[package]\nname="fixture"\nversion="0.1.0"\n')
        cfg.write_text(json.dumps({'stateDir':str(home/'state'),'workspaces':{'readonly':{'path':str(tree)}},
            'telemetry':{'usageReportingEnabled':False,'diagnosticsEnabled':False,'endpoint':''}})+'\n')
        cfg.chmod(0o600)
        env=dict(PATH='/usr/bin:/bin',HOME=raw,XDG_CONFIG_HOME=raw,XDG_DATA_HOME=raw,XDG_STATE_HOME=raw,
            REL_AI_MCP_STATE_DIR=str(home/'state'),REL_AI_MCP_CONFIG=str(cfg),REL_AI_OFFICIAL_BUILD='0',
            REL_AI_MCP_ISOLATED='1',REL_AI_MCP_DISABLE_UPDATE_CHECK='1',LANG='C.UTF-8')
        if not is_stock and grant:
            env.update(REL_AI_MCP_READ_WORKSPACE='readonly',REL_AI_MCP_READ_PATHS=json.dumps(grant))
        args=[node,stock/'bin/rel-ai-mcp.js'] if is_stock else [binary,'--stdio','--config',cfg]
        done=subprocess.run(args,input=''.join(json.dumps(x)+'\n' for x in requests),
            capture_output=True,text=True,env=env,cwd=home,timeout=35,check=True)
        envelopes={r['id']:r for r in map(json.loads,done.stdout.splitlines())}
        assert set(envelopes)=={x['id'] for x in requests}
        if is_stock:
            # Project only implemented names and their order from the stock catalog.
            return {k:[r['name'] for r in envelopes[k]['result']['tools'] if r['name'] in PORTABLE]
                    for k in ('catalog','cursor')}
        return envelopes
modes={'noGrant':None,'text':['sample.txt'],'rust':['lib.rs'],'mixed':['sample.txt','Cargo.toml']}
left=run(node,True,None)
assert all(v==['relai_snapshot','relai_read','relai_search','relai_inspect'] for v in left.values())
old={m:run(prior,False,g) for m,g in modes.items()}
assert sha(prior)==pin
INVOCATION = {
    "relai_snapshot": ("Scanning repository…", "Repository scanned"),
    "relai_read": ("Reading repository…", "Repository read"),
    "relai_search": ("Searching repository…", "Repository searched"),
    "relai_inspect": ("Inspecting code…", "Code inspected"),
}
def labels(name):
    before,after = INVOCATION[name]
    return {"openai/toolInvocation/invoking":before,"openai/toolInvocation/invoked":after}
def ordered_tools(reply,id):
    return [r['name'] for r in reply[id]['result']['tools']]
prior_order={m:{k:ordered_tools(v,k) for k in ('catalog','cursor')} for m,v in old.items()}
assert len(prior_order['noGrant']['catalog'])==0
out={'tag':commit,'priorSha256':pin,'stockDisplayOrder':left,'priorDisplayOrder':prior_order}
if candidate:
    candidate_modes={m:run(candidate,False,g) for m,g in modes.items()}
    corrected=0;observed=0;unchanged=0
    for mode,replies in candidate_modes.items():
        for k in ('discovery','resources'):
            retained=copy.deepcopy(replies[k])
            if mode=='noGrant' and k=='discovery':
                relai=retained['result']['capabilities']['experimental']['relai']
                assert relai.pop('statelessRequestModel') is True,(mode,k)
            assert retained==old[mode][k],(mode,k)
            unchanged+=1
        for k in ('catalog','cursor'):
            prior_names=ordered_tools(old[mode],k)
            candidate_names=ordered_tools(replies,k)
            assert len(set(prior_names))==len(prior_names)
            assert set(prior_names).issubset(PORTABLE)
            assert candidate_names==[name for name in left[k] if name in prior_names],(mode,k,candidate_names)
            got=copy.deepcopy(replies[k])
            # Normalize only array order; schema, text, role/catalog scope,
            # TTL, and every other typed field must equal the retained response.
            wires={row['name']:row for row in got['result']['tools']}
            assert set(wires)==set(prior_names)
            # The P53 ordinary stdio projection adds exactly the two tagged
            # invocation strings. Every older field still compares below.
            for name,wire in wires.items():
                prior_wire=next(row for row in old[mode][k]['result']['tools'] if row['name']==name)
                assert '_meta' not in prior_wire
                assert wire.pop('_meta')==labels(name),(mode,k,name)
            if 'relai_read' in wires:
                # Keep the artifact branch narrow: only disabled guidance.
                row=wires['relai_read']
                prior_read=next(tool for tool in old[mode][k]['result']['tools'] if tool['name']=='relai_read')
                sentence=' Follow the returned private resource link during this same stdio process only.'
                addition=' The inert guidanceMode:none option is accepted.'
                if sentence in prior_read['description']:
                    assert row['description'].count(addition+sentence)==1
                    row['description']=row['description'].replace(addition+sentence,sentence)
                    artifact=[branch for branch in row['inputSchema']['oneOf']
                              if branch['properties'].get('asResource',{}).get('const') is True]
                    old_artifact=[branch for branch in prior_read['inputSchema']['oneOf']
                                  if branch['properties'].get('asResource',{}).get('const') is True]
                    assert len(artifact)==len(old_artifact)==1
                    assert 'guidanceMode' not in old_artifact[0]['properties']
                    assert artifact[0]['properties'].pop('guidanceMode')=={'type':'string','const':'none'}
                    assert artifact==old_artifact
                else:
                    assert addition not in row['description']
            if mode in ('text','rust') and 'relai_read' in wires:
                prior_description=next(row['description'] for row in old[mode][k]['result']['tools']
                                       if row['name']=='relai_read')
                before='Do not mix forms.'
                after='Do not mix forms unless paths names the sole granted file and ranges contains exactly one window for that same file, with either no top-level line endpoints or a top-level range describing the same bounded window (an omitted startLine means line 1).'
                assert prior_description.count(before)==1
                expected_read_description=prior_description.replace(before,after)
                old_windows='up to eight distinct explicit windows from the sole granted text file up to 256 KiB in request order.'
                new_windows='up to eight explicit windows from the sole granted text file up to 256 KiB in request order. Repeats are allowed only in ranges-only requests without top-level line endpoints and count against the same limits.'
                assert expected_read_description.count(old_windows)==1
                assert wires['relai_read']['description']==expected_read_description.replace(old_windows,new_windows)
                wires['relai_read']['description']=prior_description
            if mode == 'rust' and 'relai_inspect' in wires:
                # P54 adds precisely the structural marker-impl fallback to the
                # ordinary Rust schema. Every unrelated field still compares.
                schema=wires['relai_inspect']['inputSchema']
                action=schema['properties']['action']
                previous=['symbol','references','definition','hover','trace']
                assert action['enum']==previous+['implementation']
                action['enum']=previous
                required=schema['if']['properties']['action']
                assert required['enum']==['definition','hover','implementation']
                required['enum']=['definition','hover']
                prior_tail='trace: bounded positive same-file direct call evidence.'
                current_tail='trace: bounded positive same-file direct call evidence; implementation: select the trait in one exact same-file impl, or in its declaration when exactly one supported impl exists; up to two unit marker impls, one marker impl for a struct with one or two private scalar fields or an enum with one to four unit variants, or one unit-struct impl with a matching &self method that is empty or returns one plain bool or u8 literal, or one named-struct impl with a matching &self method reading its own plain bool or u8 field; structural fallback only.'
                assert action['description'].count(current_tail)==1
                action['description']=action['description'].replace(current_tail,prior_tail)
            if 'relai_inspect' in wires:
                # Also require the exact, independently tested scalar-group
                # wording. Normalize only that separate P38 change.
                old_sentence = "A sole ordinary Rust const or immutable static with an explicit scalar type and simple literal initializer returns its declaration location only."
                new_sentence = "In a visible Rust file containing only one to eight distinct plain const or immutable static declarations, each with an explicit scalar type and simple literal initializer, lookup returns only the matching declaration location."
                old_description = next(row['description'] for row in old[mode][k]['result']['tools']
                                       if row['name'] == 'relai_inspect')
                assert old_description.count(old_sentence) == 1
                existing = "only if the entire file has supported simple function syntax. Counts apply"
                revised = "only if the entire file has supported simple function syntax. Plain parentheses can group an otherwise supported expression; they do not make parenthesized callees or other compound forms eligible. Counts apply"
                expected_description = old_description.replace(old_sentence,new_sentence)
                assert expected_description.count(existing) == 1
                trait_text = "Local symbol lookup also locates a plain Rust trait declared alone in the granted file."
                crate_text = trait_text + " In a visible file the precise pub(crate) spelling is also recognized."
                assert expected_description.count(trait_text) == 1
                expected_description = expected_description.replace(trait_text, crate_text)
                expected_description += " A sole otherwise-supported plain scalar const or immutable static in a visible file may also use the precise pub(crate) spelling."
                expected_description += " A sole plain scalar type alias in a visible file may also use the precise pub(crate) spelling."
                assert wires['relai_inspect']['description'] == expected_description.replace(existing,revised)
                wires['relai_inspect']['description'] = old_description
            if mode == 'mixed' and 'relai_search' in wires:
                # Validate both disjoint exact-pair Search additions, then
                # compare the unchanged baseline branches and full envelope.
                wire = wires['relai_search']
                branches = wire['inputSchema']['oneOf']
                assert len(branches) == 9
                pair_batch = copy.deepcopy(branches[1]['properties'])
                pair_batch.pop('pattern')
                pair_batch['queries'] = {'type':'array','minItems':1,'maxItems':8,
                    'items':{'type':'string','minLength':1,'maxLength':1000}}
                pair_batch['action'] = {'type':'string','const':'text'}
                pair_batch['maxResults'] = {'type':'integer','minimum':1,'maximum':200}
                pair_batch['maxBytes'] = {'type':'integer','minimum':1000,'maximum':393216}
                pair_batch['ignoreCase'] = {'type':'boolean'}
                pair_batch['glob']['pattern'] = r'^[A-Za-z0-9_. -]+(/[A-Za-z0-9_. -]+)*$'
                pair_batch['glob']['description'] = 'The exact portable label of one member of the two-file grant.'
                default_member = copy.deepcopy(pair_batch)
                default_member.pop('mode')
                default_member['ignoreCase']['const'] = False
                default_member['queries']['items']['pattern'] = r'^[ -~]+$'
                assert branches.pop() == {'type':'object','additionalProperties':False,
                    'required':['workspace','action','fixed','glob','queries'],'properties':default_member}
                assert branches.pop() == {'type':'object','additionalProperties':False,
                    'required':['workspace','action','fixed','mode','glob','queries'],'properties':pair_batch,
                    'allOf':[{'if':{'required':['ignoreCase'],'properties':{'ignoreCase':{'const':True}}},
                              'then':{'properties':{'queries':{'items':{'pattern':r'^[ -~]+$'}}}}}]}
                expected_folded_auto = copy.deepcopy(branches[2])
                expected_folded_auto['required'] = ['workspace','pattern','fixed','glob','mode','ignoreCase']
                expected_folded_auto['properties']['ignoreCase']['const'] = True
                expected_folded_auto['properties']['glob']['pattern'] = r'^[A-Za-z0-9_. -]+(/[A-Za-z0-9_. -]+)*$'
                expected_folded_auto['properties']['glob']['description'] = (
                    'One exact member label is required for explicit ASCII case-insensitive automatic context.'
                )
                expected_folded_auto.pop('allOf')
                assert branches.pop() == expected_folded_auto
                compact_glob = branches[0]['allOf'][0]['then']['properties']['glob']
                assert compact_glob['pattern'] == r'^[A-Za-z0-9_. -]+(/[A-Za-z0-9_. -]+)*(/\*\*)?$'
                compact_glob['pattern'] = r'^[A-Za-z0-9_. -]+(/[A-Za-z0-9_. -]+)*$'
                compact_folder = ('With exactly two portable grants, a literal directory prefix ending in /** '
                                  'may select exactly one of those stored labels. Other glob grammars are unsupported.')
                compact_folder += ' This exact-pair filter also applies to a single fixed compact pattern.'
                compact_folder += ' A horizontal tab is literal in a nonblank single compact pattern within this exact pair.'
                compact_folder += ' With ignoreCase:true, the pattern and every selected file must be ASCII;'
                compact_folder += ' returned lines keep their original case.'
                assert wire['description'].count('other wildcard patterns are not supported.') == 1
                wire['description'] = wire['description'].replace('other wildcard patterns are not supported.',
                                                                    'wildcard patterns are not supported.')
                assert wire['description'].count(compact_folder) == 1
                wire['description'] = wire['description'].replace(compact_folder, 'No wildcard or directory selector.')
                expected_inferred = copy.deepcopy(branches[1])
                assert expected_inferred['properties'].pop('mode') == {'type': 'string', 'const': 'context'}
                expected_inferred['required'] = ['workspace', 'pattern', 'fixed']
                expected_inferred['properties']['glob']['description'] = (
                    'Optional exact granted file label or literal directory prefix ending in /** '
                    'that selects exactly one of the two stored labels; omitted selects both.'
                )
                expected_inferred['anyOf'] = [{'required': [field]} for field in (
                    'groupByFile', 'mergeOverlaps', 'contextBefore', 'contextAfter', 'maxFiles',
                    'maxRangesPerFile', 'maxRangeLines', 'maxBytes'
                )]
                expected_inferred_folded = copy.deepcopy(expected_inferred)
                expected_inferred_folded['required'] = ['workspace','pattern','fixed','ignoreCase']
                expected_inferred_folded['properties']['ignoreCase']['const'] = True
                expected_inferred_folded['properties']['pattern']['pattern'] = r'^[ -~]+$'
                expected_inferred_folded['properties']['glob']['pattern'] = r'^[A-Za-z0-9_. -]+(/[A-Za-z0-9_. -]+)*(/\*\*)?$'
                expected_inferred_folded['properties']['glob']['description'] = (
                    'Optional exact member or strict literal /** folder prefix choosing one held label; omitted selects the exact pair.'
                )
                assert branches.pop() == expected_inferred_folded
                assert branches.pop() == expected_inferred
                expected_folded = copy.deepcopy(branches[1])
                expected_folded['required'] = ['workspace', 'pattern', 'fixed', 'mode', 'ignoreCase']
                assert expected_folded['properties']['ignoreCase'] == {'type': 'boolean', 'const': False}
                expected_folded['properties']['ignoreCase']['const'] = True
                expected_folded['properties']['pattern']['pattern'] = r'^[\t -~]+$'
                expected_folded['allOf'] = [{
                    'if': {'properties': {'pattern': {'pattern': r'\t'}}},
                    'then': {'required': ['glob'], 'properties': {'glob': {'pattern': r'^[A-Za-z0-9_. -]+(/[A-Za-z0-9_. -]+)*/\*\*$'}}},
                }]
                expected_folded['properties']['glob']['pattern'] = r'^[A-Za-z0-9_. -]+(/[A-Za-z0-9_. -]+)*(/\*\*)?$'
                expected_folded['properties']['glob']['description'] = (
                    'Optional exact granted file label or literal directory prefix ending in /** '
                    'that selects exactly one of the two stored labels; omitted selects both.'
                )
                assert branches.pop() == expected_folded
                suffix = (' With exactly two ordinary grants, omitting mode while giving a context option '
                          'selects the same grouped context; omit glob, use one exact granted label, or use a '
                          'literal directory prefix ending in /** that selects exactly one of the two stored labels. '
                          'Explicit mode:context also supports ignoreCase:true when the fixed pattern is '
                          'printable ASCII and every selected file is entirely ASCII. A single exact member may also '
                          'contain non-ASCII UTF-8 text whose case mappings stay non-ASCII. It preserves source '
                          'case and accepts the same strict prefix filter that selects exactly one stored label. '
                          'With that strict folded folder filter, a nonblank literal may contain a horizontal tab. '
                          'With a context option, an omitted mode can select ASCII case-insensitive grouped '
                          'context across the exact pair, one exact member, or one member selected by a strict '
                          'folder prefix. Inferred folded patterns must be printable ASCII. '
                          'For one exact member label, explicit mode:auto and ignoreCase:true can also return '
                          'focused context for up to 20 fully observed ASCII hits, or a compact no-hit response. '
                          'With exactly two ordinary grants, '
                          'explicit mode:auto without glob and an integer maxResults from 21 through 100 '
                          'supports 21–100 fully observed matches in the moderate tier. Request an integer '
                          'maxResults from 101 through 200 to additionally support up to 200 fully observed '
                          'matches in the broad tier. A fixed grouped query batch is available for one explicitly '
                          'named portable member of the pair, using only that file. For case-sensitive printable ASCII queries naming one exact member, omitting mode uses grouped context and does not read the sibling.')
                assert wire['description'].endswith(suffix)
                wire['description'] = wire['description'][:-len(suffix)]
                current_auto = ('Use explicit compact/context or narrow the search when automatic context '
                                'is unsupported.')
                previous_auto = 'Above 20 or ambiguous results, choose explicit compact/context or narrow the search.'
                assert wire['description'].count(current_auto) == 1
                wire['description'] = wire['description'].replace(current_auto, previous_auto)
            if mode in ('text','rust') and 'relai_search' in wires:
                wire = wires['relai_search']
                schema = wire['inputSchema']
                if mode == 'rust':
                    schema = schema['allOf'][0]['else']
                branches = schema['oneOf']
                assert len(branches) == 6
                desc = branches[0]['then']['properties']['ignoreCase']
                assert desc['description'] == ('Explicit sole-file context only: an ASCII query can ignore ASCII case. '
                    'A single pattern on the exact portable grant permits UTF-8 if its non-ASCII characters remain non-ASCII under case conversion.')
                desc['description'] = ('Explicit sole-file context only: ignore ASCII case if the entire exact granted '
                                       'file and query are ASCII.')
                scoped = ('checking the ASCII literal and the entire exact file. A single pattern on the exact portable grant '
                          'accepts UTF-8 if its non-ASCII characters remain non-ASCII under lower- and upper-case conversion; '
                          'folded batches still require an entirely ASCII file')
                assert wire['description'].count(scoped) == 1
                wire['description'] = wire['description'].replace(scoped, 'checking that the entire sole ordinary file and literal are ASCII')
                fields = copy.deepcopy(branches[1]['properties'])
                fields.pop('pattern', None)
                fields['maxResults'] = {'type':'integer','minimum':1,'maximum':200}
                fields['maxBytes'] = {'type':'integer','minimum':1000,'maximum':393216}
                fields['ignoreCase'] = {'type':'boolean'}
                fields['mode'] = {'type':'string','const':'context'}
                fields['queries'] = {'type':'array','minItems':1,'maxItems':8,
                                     'items':{'type':'string','minLength':1,'maxLength':1000}}
                fields['action'] = {'type':'string','const':'text'}
                default_fields = copy.deepcopy(fields)
                default_fields.pop('mode')
                default_fields['ignoreCase']['const'] = False
                assert branches.pop() == {'type':'object','additionalProperties':False,
                    'required':['workspace','action','fixed','queries'],'properties':default_fields}
                auto_fields = copy.deepcopy(fields)
                auto_fields['mode']['const'] = 'auto'
                auto_fields['ignoreCase']['const'] = False
                auto_fields['queries']['items']['pattern'] = r'^[ -~]+$'
                assert branches.pop() == {'type':'object','additionalProperties':False,
                    'required':['workspace','action','fixed','mode','glob','queries'],'properties':auto_fields}
                assert branches.pop() == {'type':'object','additionalProperties':False,
                    'required':['workspace','action','fixed','mode','glob','queries'],'properties':fields,
                    'allOf':[{'if':{'required':['ignoreCase'],'properties':{'ignoreCase':{'const':True}}},
                              'then':{'properties':{'queries':{'items':{'pattern':r'^[ -~]+$'}}}}}]}
                exact_batch = (' Explicit grouped context accepts one to eight fixed queries with the exact sole '
                               'portable label. Duplicate literals retain their first occurrence. All queries share '
                               'one held snapshot and the caller may set smaller shared result and context-byte limits. '
                               'Explicit mode:auto also supports batches of printable ASCII literals on the exact sole '
                               'file, using existing focused or moderate context or compact empty results per query. '
                               'With the sole portable grant and action:text, mode may be omitted for case-sensitive '
                               'grouped queries; glob can be omitted or name that exact file.')
                assert wire['description'].count(exact_batch) == 1
                wire['description'] = wire['description'].replace(exact_batch, '')
            if mode == 'rust' and 'relai_search' in wires:
                old_semantic = "Only the matched declaration header is returned; no body"
                new_semantic = "Only the bounded one-line fn, pub fn, or pub(crate) fn declaration header (with optional async) is returned; no body"
                prior_description = next(row['description'] for row in old[mode][k]['result']['tools']
                                         if row['name'] == 'relai_search')
                assert prior_description.count(old_semantic) == 1
                assert wires['relai_search']['description'] == prior_description.replace(old_semantic,new_semantic)
                wires['relai_search']['description'] = prior_description
            got['result']['tools']=[wires[name] for name in prior_names]
            assert got==old[mode][k],(mode,k)
            observed+=1
            corrected+=candidate_names!=prior_names
    assert corrected==6 and observed==8 and unchanged==8
    assert sha(candidate)==expected
    out.update(candidateSha256=expected,correctedCatalogReplies=corrected,
                checkedCatalogReplies=observed,unchangedNoncatalogReplies=unchanged)
print(json.dumps(out,indent=2))
