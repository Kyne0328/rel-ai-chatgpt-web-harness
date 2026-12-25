import assert from 'node:assert/strict';
import { randomBytes } from 'node:crypto';
import net from 'node:net';
import { test } from 'node:test';
import { hasNativeWindowsEffectOwner, invokeNativeWindowsEffect } from '../src/desktop/nativeEffectChannel.ts';

const originalPipe = process.env.REL_AI_MCP_NATIVE_DESKTOP_PIPE;
const originalParent = process.env.REL_AI_MCP_PARENT_CONTROL;
const name = () => '\\\\.\\pipe\\relai-native-' + process.pid.toString(16).padStart(8, '0')
  + '-' + randomBytes(32).toString('hex');

async function fixture(onFrame, exercise) {
  const pipeName = name();
  const sockets = new Set();
  const server = net.createServer(socket => {
    sockets.add(socket);
    socket.on('close', () => sockets.delete(socket));
    let buffer = '';
    socket.on('data', chunk => {
      buffer += chunk.toString('utf8');
      let index;
      while ((index = buffer.indexOf('\n')) !== -1) {
        const line = buffer.slice(0, index);
        buffer = buffer.slice(index + 1);
        onFrame(socket, JSON.parse(line));
      }
    });
  });
  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(pipeName, resolve);
  });
  process.env.REL_AI_MCP_PARENT_CONTROL = '1';
  process.env.REL_AI_MCP_NATIVE_DESKTOP_PIPE = pipeName;
  try {
    await exercise();
  } finally {
    process.env.REL_AI_MCP_PARENT_CONTROL = originalParent;
    process.env.REL_AI_MCP_NATIVE_DESKTOP_PIPE = originalPipe;
    for (const socket of sockets) socket.destroy();
    await new Promise(resolve => server.close(resolve));
  }
}

if (process.platform === 'win32') {
  test('Private Windows effect-channel request/lease and outcome framing', async t => {
    await t.test('refuses absent trusted native parent', () => {
      delete process.env.REL_AI_MCP_NATIVE_DESKTOP_PIPE;
      delete process.env.REL_AI_MCP_PARENT_CONTROL;
      assert.equal(hasNativeWindowsEffectOwner(), false);
      assert.throws(() => invokeNativeWindowsEffect({
        workspace: 'fixture', action: 'clipboard_read', arguments: { action: 'clipboard_read' }
      }, { check: () => {} }), { code: 'NATIVE_DESKTOP_TURN_UNAVAILABLE' });
    });

    await t.test('rechecks twice and returns the single native result', async () => {
      let checks = 0;
      await fixture((socket, frame) => {
        if (frame.version === 1 && frame.action === 'clipboard_read') {
          socket.write(JSON.stringify({phase:'recheck',requestId:frame.requestId}) + '\n');
          return;
        }
        if (frame.phase === 'recheck' && frame.ok === true) {
          socket.write(JSON.stringify({phase:'started',requestId:frame.requestId}) + '\n');
          return;
        }
        if (frame.phase === 'started' && frame.ok === true) {
          socket.write(JSON.stringify({
            phase:'result',requestId:frame.requestId,ok:true,
            result:{ok:true,platform:'win32',text:'native fixture'}
          }) + '\n');
        }
      }, async () => {
        assert.equal(hasNativeWindowsEffectOwner(), true);
        const result = await invokeNativeWindowsEffect({
          workspace:'fixture',action:'clipboard_read',arguments:{action:'clipboard_read'}
        }, {check: () => { checks++; }});
        assert.equal(result.text, 'native fixture');
      });
      assert.equal(checks,2);
    });

    await t.test('lost write acknowledgement is never safely retryable', async () => {
      await fixture((socket, frame) => {
        if (frame.version === 1 && frame.action === 'clipboard_write') {
          socket.write(JSON.stringify({phase:'started',requestId:frame.requestId}) + '\n');
        } else if (frame.phase === 'started' && frame.ok === true) {
          socket.destroy();
        }
      }, async () => {
        await assert.rejects(invokeNativeWindowsEffect({
          workspace:'fixture',action:'clipboard_write',
          arguments:{action:'clipboard_write',text:'fixture'}
        }, {check: () => {}}), {code:'CLIPBOARD_WRITE_OUTCOME_UNKNOWN'});
      });
    });

    await t.test('revoked owner refuses before native commit', async () => {
      await fixture((socket, frame) => {
        if (frame.version === 1 && frame.action === 'clipboard_read') {
          socket.write(JSON.stringify({phase:'recheck',requestId:frame.requestId}) + '\n');
        } else if (frame.phase === 'recheck' && frame.ok === false) {
          socket.write(JSON.stringify({
            phase:'result',requestId:frame.requestId,ok:false,
            error:'NATIVE_DESKTOP_TURN_UNAVAILABLE'
          }) + '\n');
        }
      }, async () => {
        await assert.rejects(invokeNativeWindowsEffect({
          workspace:'fixture',action:'clipboard_read',arguments:{action:'clipboard_read'}
        }, {check: () => { throw Error('revoked'); }}), {code:'NATIVE_DESKTOP_TURN_UNAVAILABLE'});
      });
    });
  });
} else {
  test('Private Windows effect channel remains unavailable off Windows', () => {
    assert.equal(hasNativeWindowsEffectOwner(), false);
  });
}
