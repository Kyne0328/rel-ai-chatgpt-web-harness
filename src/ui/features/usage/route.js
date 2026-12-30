import React, { lazy } from 'react';
import { NativeMonthlyAnalytics } from './native-monthly.js';

export function createUsageRoute(useDashboardSlices) {
  const StockUsage = lazy(async () => ({
    default: (await import('./react.js')).createUsageRoute(useDashboardSlices)
  }));
  return function UsageRoute({ nativeReadOnly = false } = {}) {
    return React.createElement(nativeReadOnly ? NativeMonthlyAnalytics : StockUsage);
  };
}
