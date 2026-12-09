// CI only. No permission prompts, Apple Events, screenshots, or system-wide AX scans.
/* global ObjC, $, Ref */
ObjC.import('Cocoa');
ObjC.import('ApplicationServices');
ObjC.bindFunction('AXIsProcessTrusted', ['bool', []]);
ObjC.bindFunction('AXUIElementCreateApplication', ['id', ['int']]);
ObjC.bindFunction('AXUIElementCopyAttributeValue', ['int', ['id', 'id', 'id*']]);
ObjC.bindFunction('AXUIElementGetPid', ['int', ['id', 'int*']]);
ObjC.bindFunction('AXUIElementPerformAction', ['int', ['id', 'id']]);

function attribute(element, name) {
  const value = Ref();
  return $.AXUIElementCopyAttributeValue(element, $(name), value) === 0 ? value[0] : null;
}

function items(array) {
  const children = [];
  if (array) {
    const count = Math.min(Number(array.count), 128);
    for (let i = 0; i < count; i++) children.push(array.objectAtIndex(i));
  }
  return children;
}

function text(element, name) {
  const raw = attribute(element, name);
  if (!raw) return '';
  const value = ObjC.unwrap(raw);
  return typeof value === 'string' ? value.trim() : '';
}

function hasProjectAndHealth(window) {
  const targets = new Set(['MacHostedInstallProof', 'Configuration is healthy.', '1 configured project']);
  const queue = [{element: window, web: false}];
  for (let i = 0; i < queue.length && i < 256; i++) {
    const {element, web} = queue[i];
    const inWebArea = web || text(element, 'AXRole') === 'AXWebArea';
    if (inWebArea) {
      for (const name of ['AXTitle', 'AXValue', 'AXDescription']) targets.delete(text(element, name));
      if (targets.size === 0) return true;
    }
    if (queue.length < 256) {
      for (const child of items(attribute(element, 'AXChildren'))) {
        if (queue.length === 256) break;
        queue.push({element: child, web: inWebArea});
      }
    }
  }
  return false;
}

function findWebControl(window, role, label, pid) {
  const queue = [{element: window, web: false}];
  for (let i = 0; i < queue.length && i < 256; i++) {
    const {element, web} = queue[i];
    const actualRole = text(element, 'AXRole');
    const inWebArea = web || actualRole === 'AXWebArea';
    if (inWebArea && (!role || actualRole === role) && belongsTo(element, pid) &&
        ['AXTitle', 'AXValue', 'AXDescription'].some(name => text(element, name) === label)) {
      return element;
    }
    if (queue.length < 256) {
      for (const child of items(attribute(element, 'AXChildren'))) {
        if (queue.length === 256) break;
        queue.push({element: child, web: inWebArea});
      }
    }
  }
  return null;
}

function belongsTo(element, pid) {
  const owner = Ref();
  return $.AXUIElementGetPid(element, owner) === 0 && Number(owner[0]) === pid;
}

// Invoked only with the owned installed child PID retained by Python.
function run(argv) {
  if (!$.AXIsProcessTrusted()) {
    throw new Error('Hosted osascript process lacks existing Accessibility permission; not requesting it.');
  }
  if (argv.length === 1 && argv[0] === 'preflight') return 'RELAI_MACOS_EXISTING_AX_AUTHORIZED';
  const pid = Number(argv[0]);
  const mode = argv.length === 1 ? 'projects' : argv[1];
  if (argv.length > 2 || !Number.isInteger(pid) || pid <= 1 ||
      !['projects', 'start-ready', 'start-local', 'close-running'].includes(mode)) {
    throw new Error('Invalid owned child PID or proof mode.');
  }
  const app = $.AXUIElementCreateApplication(pid);
  const deadline = Date.now() + 40000;
  while (Date.now() < deadline) {
    const windows = items(attribute(app, 'AXWindows'));
    const window = windows.length === 1 ? windows[0] : null;
    const minimized = window ? attribute(window, 'AXMinimized') : null;
    if (minimized !== null && ObjC.unwrap(minimized) === false &&
        belongsTo(window, pid) && text(window, 'AXRole') === 'AXWindow') {
      if (mode === 'start-ready' || mode === 'start-local') {
        const start = findWebControl(window, 'AXButton', 'Start local service', pid);
        const enabled = start ? attribute(start, 'AXEnabled') : null;
        if (start && enabled !== null && ObjC.unwrap(enabled) === true) {
          if (mode === 'start-ready') return 'RELAI_MACOS_PRISTINE_START_VISIBLE';
          if ($.AXUIElementPerformAction(start, $('AXPress')) !== 0) {
            throw new Error('Could not press Start local service in the installed app.');
          }
          return 'RELAI_MACOS_PRISTINE_START_PRESSED';
        }
      } else {
        const ready = mode === 'projects' ? hasProjectAndHealth(window) :
          findWebControl(window, null, 'Running: The native owner verified the local connection service.', pid);
        if (ready) {
          const close = attribute(window, 'AXCloseButton');
          if (!close || !belongsTo(close, pid) || $.AXUIElementPerformAction(close, $('AXPress')) !== 0) {
            throw new Error('Could not request normal close on the installed app’s native Close button.');
          }
          return mode === 'projects' ? 'RELAI_MACOS_INSTALLED_PROJECTS_VERIFIED' :
            'RELAI_MACOS_PRISTINE_RUNNING_AND_CLOSED';
        }
      }
    }
    $.NSThread.sleepForTimeInterval(0.2);
  }
  if (mode === 'projects') {
    throw new Error('Installed WKWebView did not expose the expected visible Projects and health labels.');
  }
  throw new Error('Installed WKWebView did not expose the expected pristine local-service control or status.');
}
