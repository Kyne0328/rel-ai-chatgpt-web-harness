import React, { lazy } from 'react';
import { NativeDevicePolicy } from './native-policy.js';

// Loading the native page must not even initialize the interactive console,
// its terminal driver, or the browser dashboard's HTTP client.
const ConsolePage = lazy(async () => ({ default: (await import('./react.js')).createDevicesRoute() }));

export function createDevicesRoute() {
  return function DevicesRoute({ nativeReadOnly = false } = {}) {
    return React.createElement(nativeReadOnly ? NativeDevicePolicy : ConsolePage);
  };
}
