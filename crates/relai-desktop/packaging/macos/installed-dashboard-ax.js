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
  const gitResult = mode === 'git-again' || mode === 'git-close';
  if (argv.length !== (gitResult ? 3 : mode === 'projects' ? 1 : 2) || !Number.isInteger(pid) || pid <= 1 ||
      !['projects', 'project-folder', 'git-open', 'git-again', 'git-close', 'start-ready', 'start-local', 'stop-local', 'close-running', 'queue-close'].includes(mode) ||
      (gitResult && !/^git version [0-9]{1,4}\.[0-9]{1,4}\.[0-9]{1,4}(?:\.(?:rc)?[0-9]{1,4})?$/.test(argv[2]))) {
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
      } else if (mode === 'stop-local') {
        const stop = findWebControl(window, 'AXButton', 'Stop local service', pid);
        const enabled = stop ? attribute(stop, 'AXEnabled') : null;
        if (stop && enabled !== null && ObjC.unwrap(enabled) === true) {
          if ($.AXUIElementPerformAction(stop, $('AXPress')) !== 0) {
            throw new Error('Could not press Stop local service in the installed app.');
          }
          return 'RELAI_MACOS_PRISTINE_STOP_PRESSED';
        }
      } else if (mode === 'projects') {
        if (hasProjectAndHealth(window)) return 'RELAI_MACOS_INSTALLED_PROJECTS_VERIFIED';
      } else if (mode === 'project-folder') {
        const button = findWebControl(window, 'AXButton', 'Open project folder for MacHostedInstallProof', pid);
        const enabled = button ? attribute(button, 'AXEnabled') : null;
        if (enabled !== null && ObjC.unwrap(enabled) === true && hasProjectAndHealth(window) &&
            findWebControl(window, null, 'Access outside projects: Off', pid)) {
          if ($.AXUIElementPerformAction(button, $('AXPress')) !== 0) {
            throw new Error('Could not open the configured project folder from the installed app.');
          }
          return 'RELAI_MACOS_INSTALLED_PROJECT_FOLDER_PRESSED';
        }
      } else if (mode === 'git-open') {
        const link = findWebControl(window, 'AXLink', 'Troubleshooting', pid);
        if (link && hasProjectAndHealth(window)) {
          if ($.AXUIElementPerformAction(link, $('AXPress')) !== 0) {
            throw new Error('Could not open Troubleshooting in the installed app.');
          }
          return 'RELAI_MACOS_INSTALLED_GIT_OPENED';
        }
      } else {
        let ready;
        if (gitResult) {
          const again = findWebControl(window, 'AXButton', 'Check again', pid);
          const enabled = again ? attribute(again, 'AXEnabled') : null;
          ready = enabled !== null && ObjC.unwrap(enabled) === true &&
            ['Git CLI', 'Passed', argv[2]].every(label => findWebControl(window, null, label, pid));
          if (ready && mode === 'git-again') {
            if ($.AXUIElementPerformAction(again, $('AXPress')) !== 0) {
              throw new Error('Could not repeat the installed Git check.');
            }
            return 'RELAI_MACOS_INSTALLED_GIT_RECHECK_PRESSED';
          }
        } else if (mode === 'queue-close') {
          // Configured owners launch on Projects. Only pristine Start stays on Overview.
          ready = ['MacQueueProof', 'MacQueueAlias', '2 configured projects', 'Configuration is healthy.']
            .every(label => findWebControl(window, null, label, pid));
        } else {
          ready = findWebControl(window, null, 'Running: The native owner verified the local connection service.', pid);
        }
        if (ready) {
          const close = attribute(window, 'AXCloseButton');
          if (!close || !belongsTo(close, pid) || $.AXUIElementPerformAction(close, $('AXPress')) !== 0) {
            throw new Error('Could not request normal close on the installed app’s native Close button.');
          }
          if (mode === 'queue-close') return 'RELAI_MACOS_QUEUE_PROJECTS_VERIFIED_AND_CLOSED';
          return gitResult ? 'RELAI_MACOS_INSTALLED_GIT_VERIFIED_AND_CLOSED' :
            'RELAI_MACOS_PRISTINE_RUNNING_AND_CLOSED';
        }
      }
    }
    $.NSThread.sleepForTimeInterval(0.2);
  }
  if (mode === 'projects') {
    throw new Error('Installed WKWebView did not expose the expected visible Projects and health labels.');
  }
  if (mode === 'queue-close') {
    throw new Error('Installed WKWebView did not expose the expected queue aliases, project count and health.');
  }
  if (mode === 'project-folder') {
    throw new Error('Installed WKWebView did not expose the expected project folder control and file access.');
  }
  if (mode === 'git-open' || gitResult) {
    throw new Error('Installed WKWebView did not expose the expected Git check or control.');
  }
  throw new Error('Installed WKWebView did not expose the expected pristine local-service control or status.');
}
