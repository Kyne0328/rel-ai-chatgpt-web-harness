"""An authentic one-file diff admission cannot run tidy_plan. Seeds disposable Git data only."""
import argparse, hashlib, importlib.util, json, os, socket, subprocess, sys, tempfile
from pathlib import Path
def main():
 a=argparse.ArgumentParser(description=__doc__);a.add_argument('service',type=Path);a.add_argument('sha256');a.add_argument('git_fixture',type=Path);v=a.parse_args()
 service=v.service.resolve(strict=True); assert hashlib.sha256(service.read_bytes()).hexdigest()==v.sha256
 assert hashlib.sha256(v.git_fixture.read_bytes()).hexdigest()=='88b734c669333dff01d70011bbf9112f5ed6ac1df9ed34efd88e449b240a1855'
 sys.dont_write_bytecode=True; spec=importlib.util.spec_from_file_location('detached_fixture',v.git_fixture);f=importlib.util.module_from_spec(spec);spec.loader.exec_module(f)
 with tempfile.TemporaryDirectory(prefix='relai-owner-tidy-') as d:
  root=Path(d); old=os.umask(0o077)
  try: project,_,env=f.setup(root)
  finally: os.umask(old)
  def oid(key):return subprocess.check_output(['/usr/bin/git','rev-parse','--verify',key],cwd=project,env=env,text=True).strip()
  sha=lambda s:hashlib.sha256(s).hexdigest()
  claim=dict(schema='relai-owner-one-file-review-v1',workspace=f.ALIAS,relPath=f.LABEL,indexSha256=sha((project/'.git/index').read_bytes()),indexedBlobSha1=oid(':'+f.LABEL),baseSha256=sha(f.INDEX),currentSha256=sha(f.TREE),branch='main',commitOid=oid('HEAD'),treeOid=oid('HEAD^{tree}'),maxBytes=2400)
  (project/'untracked.txt').write_text('synthetic unrelated untracked file\n');before=f.snapshot(root)
  parent,child=socket.socketpair();fd=os.open(project,os.O_DIRECTORY|os.O_RDONLY)
  try:
   parent.sendall(json.dumps(claim,sort_keys=True,separators=(',',':')).encode());parent.shutdown(socket.SHUT_WR)
   def descriptors():
    # Duplicate first so fd-number collisions cannot alias the sources.
    s,r=os.dup(child.fileno()),os.dup(fd);os.dup2(s,3,inheritable=True);os.dup2(r,4,inheritable=True)
   args=[('tools/list',{}),('tools/call',{'name':'relai_changes','arguments':{'action':'tidy_plan','workspace':f.ALIAS,'mode':'session_untracked'}}),('tools/list',{})]
   wire=''.join(json.dumps({'jsonrpc':'2.0','id':i,'method':m,'params':dict(p,_meta=f.META)})+'\n' for i,(m,p) in enumerate(args,1))
   res=subprocess.run([service,'--stdio','--owned-exact-diff'],input=wire,text=True,cwd=root,env=dict(env,PATH=''),preexec_fn=descriptors,close_fds=False,capture_output=True,timeout=8,check=True)
  finally:parent.close();child.close();os.close(fd)
  assert not res.stderr
  l,n,r=(json.loads(s) for s in res.stdout.splitlines()); assert [l['id'],n['id'],r['id']]==[1,2,3]
  assert l['result']==r['result']; [tool]=l['result']['tools']; assert tool['name']=='relai_changes' and tool['inputSchema']['properties']['action']=={'const':'diff'}
  assert n['result']['isError'] is True and n['result']['structuredContent']=={'ok':False,'error':'Exact Git review unavailable.'}
  assert f.snapshot(root)==before
  print(json.dumps({'serviceSha256':v.sha256,'ownerAdmission':'accepted exact one-file diff, same-UID parent','tidyPlanRefusals':1,'diffCatalogRetained':True,'syntheticFixturesUnchanged':True,'cleanEof':True}))
if __name__=='__main__': main()
