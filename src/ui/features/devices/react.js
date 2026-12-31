import React, { useCallback, useEffect, useRef, useState } from 'react';
import './styles.css';
import { fetchJson, postJson } from '../../api.js';
import { Icon } from '../../components/icons.js';
import { COLOR_THEMES } from '../../colorTokens.mjs';

const h = React.createElement;
const DEFAULTS = {
  machineAccess:{enabled:false},
  serial:{enabled:false,allowWrite:false,approvedPorts:[]},
  ssh:{enabled:false,allowInput:false,approvedHosts:[],executable:''}
};

export function createDevicesRoute() { return DevicesRoute; }

function DevicesRoute() {
  const [settings,setSettings]=useState(null);
  const [draft,setDraft]=useState(DEFAULTS);
  const [consoleDrivers,setConsoleDrivers]=useState(null);
  const [ports,setPorts]=useState([]);
  const [kind,setKind]=useState('serial');
  const [port,setPort]=useState('');
  const [baudRate,setBaudRate]=useState('115200');
  const [host,setHost]=useState('');
  const [user,setUser]=useState('admin');
  const [sshPort,setSshPort]=useState('22');
  const [session,setSession]=useState(null);
  const [capture,setCapture]=useState(false);
  const [busy,setBusy]=useState(false);
  const [error,setError]=useState('');
  const [status,setStatus]=useState('');
  const [capturePath,setCapturePath]=useState('');
  const terminalHost=useRef(null);
  const terminal=useRef(null);
  const sessionRef=useRef(null);
  const captureRef=useRef(capture);
  captureRef.current=capture;
  sessionRef.current=session;

  const refresh=useCallback(async () => {
    const result=await fetchJson('/api/devices',{cache:'no-store'});
    if (!result?.ok) throw new Error(result?.error||'Device settings unavailable.');
    const current={
      machineAccess:{...DEFAULTS.machineAccess,...result.machineAccess},
      serial:{...DEFAULTS.serial,...result.deviceAccess?.serial},
      ssh:{...DEFAULTS.ssh,...result.deviceAccess?.ssh}
    };
    setSettings({...current,generalWorkDirectory:result.generalWorkDirectory});
    setDraft(current);
  },[]);
  useEffect(() => {
    let active=true;
    void refresh().catch(e=>{if(active)setError(String(e.message||e));});
    return ()=>{active=false;};
  },[refresh]);

  const action=useCallback(async (which,args={}) => {
    const reply=await postJson('/api/devices/action',{kind:which,...args},{timeout:20000});
    if (!reply?.ok) throw new Error(reply?.error||reply?.errorCode||'Device action failed.');
    return reply;
  },[]);

  useEffect(() => {
    return () => {
      const old=sessionRef.current;
      if(old) void postJson('/api/devices/action',{kind:old.kind,action:'close',sessionId:old.sessionId},{timeout:4000}).catch(()=>{});
    };
  },[]);

  // Reading or changing a capability must not initialize a terminal, scan
  // ports, or connect. Only the optional manual console needs these drivers.
  const toggleConsole=async () => {
    if(busy||session)return;
    if(consoleDrivers){
      setConsoleDrivers(null);
      setCapture(false);
      setCapturePath('');
      return;
    }
    setBusy(true);
    setError('');
    try {
      const [{Terminal},{FitAddon}]=await Promise.all([
        import('@xterm/xterm'),import('@xterm/addon-fit'),import('@xterm/xterm/css/xterm.css')
      ]);
      setConsoleDrivers({Terminal,FitAddon});
    } catch {setError('Could not load the manual console. Try again.');}
    finally {setBusy(false);}
  };

  const open=async () => {
    setBusy(true); setError('');setCapturePath('');
    try {
      const reply=kind==='serial'
        ? await action('serial',{action:'open',port:port.trim(),baudRate:Number(baudRate)})
        : await action('ssh',{action:'open',host:host.trim(),user:user.trim(),port:Number(sshPort)});
      const id=reply.sessionId||reply.session?.sessionId;
      if(!id) throw new Error('Device opened without a session identifier.');
      setSession({kind,sessionId:id,label:kind==='ssh'?host:port});
      setStatus(kind==='ssh' ? 'SSH process started; awaiting host-key verification and authentication.' : 'Serial port opened: '+port);
    } catch(e){setError(String(e.message||e));}
    finally{setBusy(false);}
  };

  const close=async () => {
    const current=sessionRef.current;
    if(!current)return;
    setBusy(true);setError('');
    try {await action(current.kind,{action:'close',sessionId:current.sessionId});}
    catch(e){setError(String(e.message||e));}
    finally{setSession(null);setStatus('Session closed');setBusy(false);}
  };

  const refreshPorts=async () => {
    setBusy(true);setError('');
    try {
      const result=await action('serial',{action:'list'});
      setPorts(Array.isArray(result.ports)?result.ports:[]);
    } catch(e){setError(String(e.message||e));}
    finally{setBusy(false);}
  };

  const save=async event => {
    event.preventDefault();
    if(!settings||busy)return;
    setBusy(true);setError('');
    try {
      const body={
        machineAccess:{enabled:draft.machineAccess.enabled},
        serial:{
          enabled:draft.serial.enabled,allowWrite:draft.serial.allowWrite,
          approvedPorts:lines(draft.serial.approvedPorts)
        },
        ssh:{
          enabled:draft.ssh.enabled,allowInput:draft.ssh.allowInput,
          approvedHosts:lines(draft.ssh.approvedHosts),
          executable:String(draft.ssh.executable||'').trim()
        }
      };
      const result=await postJson('/api/devices/settings',body,{timeout:12000});
      if(!result?.ok) throw new Error(result?.error||'Could not save device permissions.');
      // The permission writer closes all native device sessions on success.
      setSession(null);
      await refresh();
      setStatus('Machine and device permissions saved');
    } catch(e){setError(String(e.message||e));}
    finally{setBusy(false);}
  };

  const update=(scope,field,value)=>setDraft(old=>({
    ...old,[scope]:{...old[scope],[field]:value}
  }));
  const serialAllowed=settings?.serial.enabled===true;
  const sshAllowed=settings?.ssh.enabled===true;
  const ready=kind==='serial'?serialAllowed:sshAllowed;

  return h('div',{className:'device-page settings-content', 'data-devices-react':true},
    h('section',{className:'card device-card'},
      h('div',{className:'card-head'},
        h('div',null,h('h3',null,'Device permissions'),h('p',null,'Each device and host must be explicitly approved before use.')),
        h(Icon,{name:'shield',size:18})),
      settings?h('form',{className:'card-body device-settings',onSubmit:save},
        h(Checkbox,{text:'Enable projectless machine commands',checked:draft.machineAccess.enabled,
          onChange:v=>update('machineAccess','enabled',v)}),
        h('h4',null,'USB / serial'),
        h(Checkbox,{text:'Enable serial device sessions',checked:draft.serial.enabled,
          onChange:v=>update('serial','enabled',v)}),
        h(Checkbox,{text:'Allow serial writes',checked:draft.serial.allowWrite,
          onChange:v=>update('serial','allowWrite',v)}),
        h(Field,{label:'Approved serial ports (one per line)',id:'device-approved-serial'},
          h('textarea',{id:'device-approved-serial',rows:2,value:joined(draft.serial.approvedPorts),
            onChange:e=>update('serial','approvedPorts',e.target.value),placeholder:'COM3'})),
        h('h4',null,'SSH'),
        h(Checkbox,{text:'Enable SSH device sessions',checked:draft.ssh.enabled,onChange:v=>update('ssh','enabled',v)}),
        h(Checkbox,{text:'Allow interactive SSH input',checked:draft.ssh.allowInput,onChange:v=>update('ssh','allowInput',v)}),
        h(Field,{label:'Approved SSH hosts (one per line)',id:'device-approved-hosts'},
          h('textarea',{id:'device-approved-hosts',rows:2,value:joined(draft.ssh.approvedHosts),
            onChange:e=>update('ssh','approvedHosts',e.target.value),placeholder:'192.168.1.1'})),
        h(Field,{label:'Local OpenSSH executable (absolute path)',id:'device-ssh-executable'},
          h('input',{id:'device-ssh-executable',value:draft.ssh.executable,
            onChange:e=>update('ssh','executable',e.target.value),placeholder:'C:\\Windows\\System32\\OpenSSH\\ssh.exe'})),
        h('button',{type:'submit',disabled:busy},'Save permissions'),
        h('p',{className:'device-help'},'General work directory: ',h('code',null,settings.generalWorkDirectory))
      ):error?null:h('p',{className:'card-body',role:'status'},'Reading device permissions…')
    ),
    h('section',{className:'card device-card'},
      h('div',{className:'card-head device-head'},
        h('div',null,h('h3',null,'Manual console'),h('p',null,'Optional. MCP tools work without this console.')),
        h('button',{type:'button',className:'secondary','aria-expanded':!!consoleDrivers,
          disabled:busy||!!session||!settings,onClick:toggleConsole},consoleDrivers?'Hide console':'Open console')),
      consoleDrivers?h('div',{className:'card-body'},
        h('span',{className:'device-state',role:'status'},session?'Session started · '+session.kind:'No active session'),
        h('div',{className:'device-tabs',role:'group','aria-label':'Connection type'},
          ['serial','ssh'].map(value=>h('button',{
            key:value,type:'button',className:kind===value?'secondary is-selected':'secondary',
            disabled:!!session,'aria-pressed':kind===value,onClick:()=>setKind(value)
          },value==='serial'?'USB / serial':'SSH'))),
        !ready?h('p',{className:'device-help'},'Enable this connection type in Device permissions before connecting.'):null,
        kind==='serial'
          ? h('div',{className:'device-form-grid'},
              h(Field,{label:'Serial port',id:'device-port'},
                h('input',{id:'device-port',value:port,onChange:e=>setPort(e.target.value),placeholder:'COM3 or /dev/ttyUSB0',disabled:!!session})),
              h(Field,{label:'Baud rate',id:'device-baud'},
                h('select',{id:'device-baud',value:baudRate,onChange:e=>setBaudRate(e.target.value),disabled:!!session},
                  ['9600','19200','38400','57600','115200','230400','460800','921600'].map(v=>h('option',{key:v,value:v},v)))),
              h('div',{className:'device-form-actions'},
                h('button',{type:'button',className:'secondary',onClick:refreshPorts,disabled:busy||!serialAllowed},'Scan ports'),
                ports.length?h('select',{'aria-label':'Detected serial ports',value:port,onChange:e=>setPort(e.target.value),disabled:!!session},
                  h('option',{value:''},'Select detected port'),ports.map(p=>h('option',{key:p.portName,value:p.portName},p.portName))):null))
          : h('div',{className:'device-form-grid'},
              h(Field,{label:'Approved host or IP',id:'device-host'},
                h('input',{id:'device-host',value:host,onChange:e=>setHost(e.target.value),placeholder:'192.168.1.1',disabled:!!session})),
              h(Field,{label:'SSH user',id:'device-user'},
                h('input',{id:'device-user',value:user,onChange:e=>setUser(e.target.value),autoComplete:'off',disabled:!!session})),
              h(Field,{label:'Port',id:'device-ssh-port'},
                h('input',{id:'device-ssh-port',type:'number',min:1,max:65535,value:sshPort,onChange:e=>setSshPort(e.target.value),disabled:!!session}))),
        h('div',{className:'device-form-actions'},
          session
            ? h('button',{type:'button',className:'secondary',onClick:close,disabled:busy},'Disconnect')
            : h('button',{type:'button',onClick:open,disabled:busy||!ready||!(kind==='serial'?port:host)},'Connect'),
          h('label',{className:'device-checkbox'},h('input',{type:'checkbox',checked:capture,onChange:e=>setCapture(e.target.checked)}),
            'Save received console bytes to general-work')),
        h('div',{className:'device-terminal-wrap'},
          h('div',{className:'device-terminal-header'},
            h(Icon,{name:'terminal',size:16}),
            h('span',null,session?session.label:'Disconnected'),
            h('span',{className:'device-terminal-hint'},'Click terminal to type · Ctrl+C sends interrupt')),
          h('div',{ref:terminalHost,className:'device-terminal',role:'group','aria-label':'Interactive device terminal',tabIndex:0})),
        capturePath?h('p',{className:'device-help'},'Capture: ',h('code',null,capturePath)):null,
        h('p',{className:'device-help'},'Console contents are not included in Activity. Operations and byte counts are recorded without transcripts.'),
        h(TerminalBridge,{...consoleDrivers,host:terminalHost,terminal,session,action,captureRef,setError,setCapturePath})
      ):null
    ),
    error?h('div',{role:'alert',className:'device-error'},error):null,
    status?h('p',{role:'status',className:'device-status'},status):null
  );
}

function TerminalBridge({Terminal,FitAddon,host,terminal,session,action,captureRef,setError,setCapturePath}) {
  useEffect(()=>{
    const target=host.current;
    if(!target)return undefined;
    const instance=new Terminal({
      cursorBlink:true,convertEol:false,scrollback:2000,screenReaderMode:true,
      fontFamily:'Geist Mono Variable, Cascadia Code, monospace',
      fontSize:13,theme:{
        background:COLOR_THEMES.dark.deviceTerminalBackground,
        foreground:COLOR_THEMES.dark.deviceTerminalForeground,
        cursor:COLOR_THEMES.dark.deviceTerminalCursor
      }
    });
    const fit=new FitAddon();
    instance.loadAddon(fit);
    instance.open(target);fit.fit();
    terminal.current=instance;
    instance.writeln(session?'Session started.':'Select a device and connect to start an interactive session.');
    const observer=new ResizeObserver(()=>fit.fit());
    observer.observe(target);
    const send=instance.onData(data=>{
      if(!session)return;
      void action(session.kind,{action:'write',sessionId:session.sessionId,
        dataBase64:bytesToBase64(new TextEncoder().encode(data))})
        .catch(e=>setError(String(e.message||e)));
    });
    const resize=instance.onResize(size=>{
      if(!session||session.kind!=='ssh')return;
      void action('ssh',{action:'resize',sessionId:session.sessionId,cols:size.cols,rows:size.rows}).catch(()=>{});
    });
    return ()=>{send.dispose();resize.dispose();observer.disconnect();instance.dispose();terminal.current=null;};
  },[Terminal,FitAddon,session,action,host,terminal,setError]);

  useEffect(()=>{
    if(!session)return undefined;
    let disposed=false,busy=false;
    const poll=async()=>{
      if(busy||disposed||document.visibilityState==='hidden')return;
      busy=true;
      try{
        const reply=await action(session.kind,{action:'read',sessionId:session.sessionId,
          maxBytes:8192,waitMs:0,capture:captureRef.current});
        if(disposed)return;
        if(reply.dataBase64)terminal.current?.write(base64ToBytes(reply.dataBase64));
        if(reply.capturePath)setCapturePath(reply.capturePath);
      }catch(e){if(!disposed){setError(String(e.message||e));disposed=true;}}
      finally{busy=false;}
    };
    const timer=setInterval(()=>{void poll();},500);
    void poll();
    return ()=>{disposed=true;clearInterval(timer);};
  },[session,action,terminal,captureRef,setError,setCapturePath]);
  return null;
}

function Field({label,id,children}) {
  return h('div',{className:'device-field'},h('label',{htmlFor:id},label),children);
}
function Checkbox({text,checked,onChange}) {
  return h('label',{className:'device-checkbox'},
    h('input',{type:'checkbox',checked:!!checked,onChange:e=>onChange(e.target.checked)}),text);
}
function joined(value){return Array.isArray(value)?value.join('\n'):String(value||'');}
function lines(value){return joined(value).split(/[\n,]/).map(v=>v.trim()).filter(Boolean);}
function bytesToBase64(bytes){
  let value='';for(const byte of bytes)value+=String.fromCharCode(byte);return btoa(value);
}
function base64ToBytes(value){
  const raw=atob(value);return Uint8Array.from(raw,ch=>ch.charCodeAt(0));
}
