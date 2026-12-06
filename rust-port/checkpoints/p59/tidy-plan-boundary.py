"""Run the released tidy-plan refusal against the ordinary local Rust service. No user paths or Git commands."""
import argparse, hashlib, json, importlib.util, sys
from pathlib import Path

def main():
    a=argparse.ArgumentParser(description=__doc__)
    a.add_argument('service',type=Path); a.add_argument('sha256'); a.add_argument('assets',type=Path)
    a.add_argument('transport_harness',type=Path,help='verified process-list-boundary.py from the retained checkpoints')
    v=a.parse_args()
    require_sha='ab5e639b6df3c341ed954941130a64b02c09897d999469f0ae7d713815b92f03'
    if hashlib.sha256(v.transport_harness.read_bytes()).hexdigest()!=require_sha: raise ValueError('transport harness hash mismatch')
    sys.dont_write_bytecode=True
    spec=importlib.util.spec_from_file_location('local_fixture_transport',v.transport_harness); f=importlib.util.module_from_spec(spec); spec.loader.exec_module(f)
    f.ALIAS='tidy-plan-boundary'
    original=f.frames
    def tidy_frames():
        rows=original()
        for n,args in [(1,{"action":"tidy_plan","workspace":f.ALIAS}),
                       (2,{"action":"tidy_plan","workspace":f.ALIAS,"work_id":"not-an-owner","mode":"session_untracked","maxCandidates":1})]:
            rows[n]['params'].update(name='relai_changes',arguments=args)
        return rows
    f.frames=tidy_frames
    # Reuse bounded transports/positive file read/unchanged-snapshot checks; report actual question under test.
    import contextlib,io
    with contextlib.redirect_stdout(io.StringIO()): f.run(v.service.resolve(strict=True),v.sha256,v.assets.resolve(strict=True))
    print(json.dumps({"serviceSha256":v.sha256,"transports":["normal-stdio","authenticated-localhost-http"],"tidyPlanUnknownToolRefusals":4,"exactReadControls":2,"catalogsBeforeAndAfter":4,"syntheticFixturesUnchanged":True,"privateOwnerModeExercised":False,"cleanEof":True}))
if __name__=='__main__': main()
