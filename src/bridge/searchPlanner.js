const AUTO_CONTEXT_TIERS = {
  focused: {
    contextBefore: 3,
    contextAfter: 5,
    maxFiles: 20,
    maxRangesPerFile: 20,
    maxRangeLines: 80,
    maxBytes: 16 * 1024
  },
  moderate: {
    contextBefore: 3,
    contextAfter: 5,
    maxFiles: 10,
    maxRangesPerFile: 8,
    maxRangeLines: 80,
    maxBytes: 16 * 1024
  },
  broad: {
    contextBefore: 2,
    contextAfter: 4,
    maxFiles: 5,
    maxRangesPerFile: 4,
    maxRangeLines: 60,
    maxBytes: 12 * 1024
  }
};

const CONTEXT_OPTION_KEYS = [
  "contextBefore",
  "contextAfter",
  "groupByFile",
  "mergeOverlaps",
  "maxFiles",
  "maxRangesPerFile",
  "maxRangeLines",
  "maxBytes"
];

function resolveSearchPlan(args = {}, result = {}) {
  const mode = requestedSearchMode(args);
  if (mode === "compact") return { requestedMode: mode, effectiveMode: "compact" };
  if (mode === "context") return { requestedMode: mode, effectiveMode: "context", contextArgs: args };

  const matchCount = resolvedMatchCount(result);
  if (matchCount === 0) {
    return { requestedMode: "auto", effectiveMode: "compact", autoTier: "empty" };
  }
  const autoTier = autoTierForMatchCount(matchCount);
  return {
    requestedMode: "auto",
    effectiveMode: "context",
    autoTier,
    selectionStrategy: "path-and-match-density",
    contextArgs: {
      ...AUTO_CONTEXT_TIERS[autoTier],
      ...args,
      mode: "auto"
    }
  };
}

function resolvedMatchCount(result) {
  if (Number.isInteger(result.matchCount)) return result.matchCount;
  return Array.isArray(result.matches) ? result.matches.length : 0;
}

function autoTierForMatchCount(matchCount) {
  if (matchCount <= 20) return "focused";
  if (matchCount <= 100) return "moderate";
  return "broad";
}

function requestedSearchMode(args = {}) {
  const explicitMode = args.mode != null && String(args.mode).trim() !== "";
  if (explicitMode) return normalizeMode(args.mode);
  if (CONTEXT_OPTION_KEYS.some((key) => Object.hasOwn(args, key))) return "context";
  return "auto";
}

function normalizeMode(value) {
  const mode = String(value || "auto").trim().toLowerCase();
  if (!new Set(["auto", "compact", "context"]).has(mode)) {
    throw new Error("relai_search mode must be one of: auto, compact, context.");
  }
  return mode;
}

export { rankMatchGroups } from './searchRankingProjection.js';
export { resolveSearchPlan };
