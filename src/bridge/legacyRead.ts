// Legacy-only Read effect. Selected Linux npm packages replace the compiled
// module with an import-free refusal; source and other products retain it.
import fs from 'node:fs';
import * as path from 'node:path';
import * as crypto from 'node:crypto';
import { collectTextFiles, collectOptionsFromWorkspace, looksBinary } from '../safety.js';
import { resolveWorkspaceSourcePath } from '../workspaceSources.js';
import { resolvePolicy } from '../policyResolver.js';
import { resolveBudget } from '../budgetResolver.ts';
import * as sessionCache from '../sessionCache.js';
import { clampNumber } from './limits.js';
import { readAuthorizedRetainedCursor } from './readCursor.js';
import { createReadSelection, projectReadFile, selectReadContent } from './readSelection.js';
import { readDiscoveredSkillAsync } from '../skillDiscovery.js';
import { readAdmittedNativeDirectory, readAdmittedNativeOrdinaryFiles, readAdmittedNativeProjectSkill, readAdmittedNativeRetainedOutput, withPinnedRetainedSource } from '../nativeOrdinaryRead.js';

type BridgeRecord = Record<string, any>;
type BridgeConfig = BridgeRecord;
type BridgeArgs = BridgeRecord;
type BridgeContext = BridgeRecord;
type BridgeValue = any;

interface BridgeWorkspace extends BridgeRecord {
  alias: string;
  path: string;
  context?: BridgeRecord;
}

interface BridgeReadRequest extends BridgeRecord {
  paths: BridgeValue[];
  sessionActive: boolean;
  maxBytes: number;
}

const DEFAULT_MAX_READ_BYTES = 1024 * 1024;
const DEFAULT_CONNECTOR_READ_BYTES = 128 * 1024;
const DEFAULT_MAX_TOTAL_READ_BYTES = 16 * 1024 * 1024;
const DEFAULT_CONNECTOR_TOTAL_READ_BYTES = 1024 * 1024;
const LARGE_RANGE_STREAM_THRESHOLD = 512 * 1024;
const RANGE_READ_CHUNK_BYTES = 64 * 1024;
const READ_IO_CONCURRENCY = 12;

async function relaiReadAsync(workspace: BridgeWorkspace, config: BridgeConfig, args: BridgeArgs = {}, context: BridgeContext = {}) {
  if (args.byteOffset !== undefined && (!args.outputRef || args.asResource === true)) {
    throw new Error('relai_read byteOffset requires outputRef and cannot be combined with asResource.');
  }
  if (args.asResource === true) return readArtifactLink(workspace, args, context);
  if (args.outputRef) return readSpilledOutput(workspace, config, args, context);
  if (args.skill) {
    if ((Array.isArray(args.paths) && args.paths.length) || (Array.isArray(args.ranges) && args.ranges.length)) {
      throw new Error('relai_read skill cannot be combined with paths or ranges.');
    }
    const native = await readAdmittedNativeProjectSkill(workspace, config, args, context);
    if (native !== null) return native;
    const item = await readDiscoveredSkillAsync(workspace, args.skill, { maxBytes: args.maxBytes, config, signal: context.signal, deadlineAt: context.deadlineAtMs });
    return {
      ok: true,
      workspace: workspace.alias,
      items: [item],
      skipped: [],
      requestedCount: 1,
      returnedCount: 1,
      ...(item.truncated ? { truncated: true } : {})
    };
  }
  const request = prepareReadRequest(workspace, config, args, context);
  const resolveAdmittedPath = (file: string) => resolveWorkspaceSourcePath(workspace, file, { operation: 'read' });
  const native = request.paths.length <= 4
    ? await readAdmittedNativeOrdinaryFiles(workspace, config, args, request,
      request.paths.map((target, index) => readOptions(request, target, index).lineRange || null),
      context, resolveAdmittedPath)
    : null;
  // An admitted descriptor-backed call has its final Read result. Do not
  // reconstruct it in JavaScript or replay it through the legacy reader.
  if (native !== null) return native;
  if (request.paths.length === 1) {
    const directory = await readAdmittedNativeDirectory(workspace, config, args, request, context, resolveAdmittedPath);
    if (directory !== null) return directory;
  }
  const results = await mapWithConcurrency(request.paths, READ_IO_CONCURRENCY, (requested, index) => readSingleItemAsync(
    workspace,
    config,
    requested,
    request.sessionActive,
    request.maxBytes,
    args,
    readOptions(request, requested, index)
  ));
  return collectReadResults(workspace, results);
}

async function readArtifactLink(workspace: BridgeWorkspace, args: BridgeArgs, context: BridgeContext) {
  if (args.skill || args.outputRef || (Array.isArray(args.ranges) && args.ranges.length) || args.startLine != null || args.endLine != null) {
    throw new Error('relai_read asResource cannot be combined with skill, outputRef, ranges, startLine, or endLine.');
  }
  if (!Array.isArray(args.paths) || args.paths.length !== 1) {
    throw new Error('relai_read asResource requires exactly one file in paths.');
  }
  const { takeAdmittedReadInput } = await import('../tools/callTool.js');
  const artifact = await takeAdmittedReadInput(context.issuerReadTicket, 'artifact');
  return {
    ok: true,
    workspace: workspace.alias,
    items: [{
      type: 'artifact',
      path: artifact.path,
      sha256: artifact.sha256,
      bytes: artifact.bytes,
      mimeType: artifact.mimeType,
      name: artifact.name,
      expiresAt: artifact.expiresAt,
      resourceUri: artifact.resourceLink.uri
    }],
    resourceLink: artifact.resourceLink,
    skipped: [],
    requestedCount: 1,
    returnedCount: 1
  };
}

async function readSpilledOutput(workspace: BridgeWorkspace, config: BridgeConfig, args: BridgeArgs, context: BridgeContext) {
  if (args.skill || (Array.isArray(args.paths) && args.paths.length) || (Array.isArray(args.ranges) && args.ranges.length)) {
    throw new Error('relai_read outputRef cannot be combined with paths, ranges, or skill.');
  }
  const { takeAdmittedReadInput } = await import('../tools/callTool.js');
  const spill = takeAdmittedReadInput(context.issuerReadTicket, 'spill');
  const defaultMaxBytes = context.connector ? DEFAULT_CONNECTOR_READ_BYTES : DEFAULT_MAX_READ_BYTES;
  const maxBytes = clampNumber(args.maxBytes, 1000, 10 * 1024 * 1024, defaultMaxBytes);
  if (args.byteOffset !== undefined) {
    if (typeof args.byteOffset !== 'number' || !Number.isSafeInteger(args.byteOffset) || args.byteOffset < 0) {
      throw new Error('relai_read byteOffset must be a non-negative safe integer.');
    }
    if (args.startLine !== undefined || args.endLine !== undefined) {
      throw new Error('relai_read byteOffset cannot be combined with startLine or endLine.');
    }
    const request = {maxBytes:Math.floor(maxBytes), byteOffset:args.byteOffset};
    return readAuthorizedRetainedCursor(spill, workspace.alias, request.byteOffset, request.maxBytes,
      (consume: (source: fs.promises.FileHandle) => Promise<BridgeRecord>) =>
        withPinnedRetainedSource(workspace, config, spill, request, context, consume));
  }
  const lineRange = normalizeReadLineRange(args);
  const native = await readAdmittedNativeRetainedOutput(workspace, config, spill, {
    maxBytes: Math.floor(maxBytes),
    ...(lineRange ? { startLine: lineRange.startLine } : {}),
    ...(lineRange?.endLine != null ? { endLine: lineRange.endLine } : {})
  }, context);
  if (native !== null) return native;
  const data = await fs.promises.readFile(spill.file);
  const text = data.toString('utf8');
  const selection = selectReadContent(text, lineRange, maxBytes);
  return {
    ok: true,
    workspace: workspace.alias,
    items: [{
      type: 'output',
      outputRef: spill.outputRef,
      bytes: spill.bytes,
      returnedBytes: selection.returnedBytes,
      lineCount: selection.totalLines,
      truncated: selection.truncated,
      ...(selection.truncated ? { hint: `Output spill truncated for this read. Re-call relai_read with outputRef plus startLine/endLine (spill has ${selection.totalLines} lines), or byteOffset: 0 for bounded byte chunks.` } : {}),
      ...(selection.lineRange ? { lineRange: selection.lineRange } : {}),
      content: selection.content
    }],
    skipped: [],
    requestedCount: 1,
    returnedCount: 1,
    ...(selection.truncated ? { truncated: true } : {})
  };
}

function prepareReadRequest(workspace: BridgeWorkspace, config: BridgeConfig, args: BridgeArgs, context: BridgeContext): BridgeReadRequest {
  const normalizedRanges = normalizeReadRanges(args.ranges);
  const explicitPaths = Array.isArray(args.paths) && args.paths.length > 0;
  const paths = explicitPaths ? args.paths : normalizedRanges.entries.map((entry: BridgeRecord) => entry.path);
  if (paths.length === 0) throw new Error("relai_read requires paths or ranges.");
  const policy = resolvePolicy(workspace, config || {});
  const sessionActive = policy?.sessionActive === true;
  const baseReadBytes = context.connector ? DEFAULT_CONNECTOR_READ_BYTES : DEFAULT_MAX_READ_BYTES;
  const defaultMaxBytes = resolveBudget(baseReadBytes, policy, config || {});
  const requestedMaxBytes = clampNumber(args.maxBytes, 1000, 10 * 1024 * 1024, defaultMaxBytes);
  const totalBudget = context.connector ? DEFAULT_CONNECTOR_TOTAL_READ_BYTES : DEFAULT_MAX_TOTAL_READ_BYTES;
  return {
    paths,
    sessionActive,
    maxBytes: Math.min(requestedMaxBytes, Math.max(1000, Math.floor(totalBudget / paths.length))),
    lineRange: normalizeReadLineRange(args),
    rangesByPath: normalizedRanges.byPath,
    orderedRanges: explicitPaths ? null : normalizedRanges.entries.map((entry: BridgeRecord) => entry.range),
    guidanceMode: normalizeReadGuidanceMode(args.guidanceMode, context.connector ? "compact" : "full")
  };
}

function readOptions(request: BridgeReadRequest, requested: BridgeValue, index: number): BridgeRecord {
  return {
    lineRange: request.orderedRanges?.[index] || request.rangesByPath.get(readRangeKey(requested)) || request.lineRange,
    guidanceMode: request.guidanceMode
  };
}

function collectReadResults(workspace: BridgeWorkspace, results: BridgeRecord[]) {
  const items = [];
  const skipped = [];
  for (const result of results) {
    if (result.item) items.push(result.item);
    if (result.skipped) skipped.push(result.skipped);
  }
  const ok = items.length > 0;
  const requestedCount = results.length;
  const returnedCount = items.length;
  return {
    ok,
    workspace: workspace.alias,
    items,
    skipped,
    requestedCount,
    returnedCount,
    ...(ok && skipped.length > 0 ? { partial: true } : {}),
    ...(items.some(item => item?.truncated === true) ? { truncated: true } : {}),
    ...(!ok ? { error: `None of the requested paths could be read. ${skipped.length} path(s) were skipped.` } : {})
  };
}

async function mapWithConcurrency(items: BridgeValue[], limit: number, mapper: (item: BridgeValue, index: number) => Promise<BridgeRecord> | BridgeRecord): Promise<BridgeRecord[]> {
  const results = new Array(items.length);
  let nextIndex = 0;
  async function worker() {
    while (nextIndex < items.length) {
      const index = nextIndex++;
      results[index] = await mapper(items[index], index);
    }
  }
  const workerCount = Math.min(Math.max(1, limit), items.length);
  await Promise.all(Array.from({ length: workerCount }, worker));
  return results;
}

// startLine/endLine apply to the whole batch, which forced one call per file whenever
// two files needed different windows. `ranges` overrides the batch window for the paths
// it names, so a multi-file targeted read is a single round trip.
function normalizeReadRanges(ranges: unknown): BridgeRecord {
  const byPath = new Map<string, BridgeRecord>();
  const entries: BridgeRecord[] = [];
  if (ranges == null) return { byPath, entries };
  if (!Array.isArray(ranges)) throw new Error("relai_read ranges must be an array of { path, startLine, endLine } objects.");
  for (const entry of ranges) {
    if (!entry || typeof entry !== "object" || Array.isArray(entry)) {
      throw new Error("relai_read ranges entries must be objects shaped { path, startLine, endLine }.");
    }
    const key = readRangeKey(entry.path);
    if (!key) throw new Error("relai_read ranges entries require a non-empty path.");
    const range = normalizeReadLineRange(entry);
    if (!range) throw new Error(`relai_read ranges entry for ${entry.path} requires startLine or endLine.`);
    byPath.set(key, range);
    entries.push({ path: entry.path, range });
  }
  return { byPath, entries };
}

// Match on the caller's own spelling of the path so a range lines up with the entry in
// `paths` without depending on how the path later resolves.
function readRangeKey(value: unknown): string {
  return String(value ?? "").trim().replaceAll("\\", "/").replace(/^\.\//, "");
}

async function readSingleItemAsync(workspace: BridgeWorkspace, config: BridgeConfig, requested: BridgeValue, sessionActive: boolean, maxBytes: number, args: BridgeArgs, options: BridgeRecord): Promise<BridgeRecord> {
  try {
    const safe = resolveWorkspaceSourcePath(workspace, requested, { operation: "read" });
    for (let attempt = 0; attempt < 2; attempt += 1) {
      const stat = await fs.promises.stat(safe.absolutePath);
      if (!stat.isFile()) {
        return stat.isDirectory()
          ? { item: readDirectory(workspace, safe, args) }
          : { skipped: { path: String(requested), reason: "not a file or directory" } };
      }
      const content = await readTextContentAsync(workspace, safe, stat, sessionActive, options, maxBytes);
      const after = await fs.promises.stat(safe.absolutePath);
      if (sessionCache.sameFileStat(stat, after)) {
        const { data, text, cacheHit, sha256, selection } = content;
        if (data === null && !cacheHit) {
          return { skipped: { path: safe.relativePath, reason: "binary-looking file" } };
        }
        return { item: projectReadFile({
          label:safe.relativePath, sha256, bytes:stat.size, text, selection,
          range:options.lineRange, maxBytes, mode:options.guidanceMode,
          secondary:!safe.primarySource, cacheHit:sessionActive ? cacheHit : undefined
        }) };
      }
      sessionCache.invalidatePath(workspace.alias, safe.absolutePath);
    }
    throw new Error("File changed while reading; retry for a consistent snapshot.");
  } catch (error) {
    return { skipped: { path: String(requested), reason: error instanceof Error ? error.message : String(error) } };
  }
}

function cachedReadContent(workspace: BridgeWorkspace, safe: BridgeRecord, stat: fs.Stats, sessionActive: boolean): BridgeRecord | null {
  if (!sessionActive) return null;
  const cached = sessionCache.getCachedReadEntry(workspace.alias, safe.absolutePath, stat);
  if (cached === null) return null;
  return {
    data: null,
    text: cached.content,
    cacheHit: true,
    sha256: cached.sha256 || sha256Text(cached.content)
  };
}

function finalizeReadContent(workspace: BridgeWorkspace, safe: BridgeRecord, stat: fs.Stats, sessionActive: boolean, data: Buffer): BridgeRecord {
  if (looksBinary(data)) return { data: null, text: "", cacheHit: false, sha256: null };
  const text = data.toString("utf8");
  const sha256 = sha256Buffer(data);
  if (sessionActive) {
    sessionCache.setCachedRead(workspace.alias, safe.absolutePath, stat, text, { sha256, bytes: data.length });
  }
  return { data, text, cacheHit: false, sha256 };
}

async function readTextContentAsync(workspace: BridgeWorkspace, safe: BridgeRecord, stat: fs.Stats, sessionActive: boolean, options: BridgeRecord = {}, maxBytes = DEFAULT_MAX_READ_BYTES): Promise<BridgeRecord> {
  const cached = cachedReadContent(workspace, safe, stat, sessionActive);
  if (cached) return cached;
  if (options.guidanceMode !== 'full' && stat.size >= LARGE_RANGE_STREAM_THRESHOLD) {
    const cachedMetadata = sessionCache.getCachedFileMetadata(workspace.alias, safe.absolutePath, stat);
    const ranged = await readLargeTextRangeAsync(safe.absolutePath, stat, options.lineRange || { startLine: 1 }, maxBytes, cachedMetadata);
    if (ranged.metadata) {
      sessionCache.setCachedFileMetadata(workspace.alias, safe.absolutePath, stat, ranged.metadata);
    }
    if (!options.lineRange && ranged.selection) ranged.selection.lineRange = null;
    return ranged;
  }
  const data = await fs.promises.readFile(safe.absolutePath);
  return finalizeReadContent(workspace, safe, stat, sessionActive, data);
}

async function readLargeTextRangeAsync(file: string, stat: fs.Stats, requestedRange: BridgeRecord, maxBytes: number, cachedMetadata: BridgeRecord | null = null): Promise<BridgeRecord> {
  const selection = createReadSelection(requestedRange, maxBytes);
  const fullScan = !cachedMetadata || !Number.isFinite(requestedRange.endLine);
  const hash = fullScan ? crypto.createHash('sha256') : null;
  const handle = await fs.promises.open(file, 'r');
  let position = 0;
  try {
    while (position < stat.size) {
      const buffer = Buffer.allocUnsafe(Math.min(RANGE_READ_CHUNK_BYTES, stat.size - position));
      const { bytesRead } = await handle.read(buffer, 0, buffer.length, position);
      if (!bytesRead) break;
      const chunk = buffer.subarray(0, bytesRead);
      if (position === 0 && looksBinary(chunk)) return { data: null, text: '', cacheHit: false, sha256: null };
      hash?.update(chunk);
      selection.feed(chunk);
      position += bytesRead;
      if (!fullScan && selection.pastEnd) break;
    }
  } finally {
    await handle.close();
  }
  const selected = selection.finish(fullScan ? undefined : cachedMetadata!.totalLines, true);
  const sha256 = fullScan ? hash!.digest('hex') : cachedMetadata!.sha256;
  return {
    data: Buffer.alloc(0), text: selected.content, cacheHit: Boolean(cachedMetadata), sha256,
    ...(fullScan ? { metadata: { sha256, totalLines: selected.totalLines, bytes: stat.size } } : {}),
    selection: selected
  };
}

function normalizeReadLineRange(args: BridgeArgs = {}): BridgeRecord | null {
  const startLine = optionalPositiveInteger(args.startLine, "startLine");
  const endLine = optionalPositiveInteger(args.endLine, "endLine");
  if (startLine != null && endLine != null && endLine < startLine) {
    throw new Error("relai_read endLine must be greater than or equal to startLine.");
  }
  return startLine == null && endLine == null ? null : { startLine: startLine || 1, endLine };
}

function optionalPositiveInteger(value: unknown, label: string): number | null {
  if (value == null || value === "") return null;
  const number = Number(value);
  if (!Number.isInteger(number) || number < 1 || number > 10000000) {
    throw new Error(`relai_read ${label} must be a positive integer no greater than 10000000.`);
  }
  return number;
}

function normalizeReadGuidanceMode(value: unknown, fallback: string): string {
  const mode = String(value || fallback || "full").trim().toLowerCase();
  if (!["full", "compact", "none"].includes(mode)) {
    throw new Error("relai_read guidanceMode must be one of: full, compact, none.");
  }
  return mode;
}

function readDirectory(workspace: BridgeWorkspace, safe: BridgeRecord, args: BridgeArgs): BridgeRecord {
  const maxEntries = clampNumber(args.maxEntries, 1, 20000, 1000);
  const sourcePrefix = safe.sourceRelativePath === "." ? "" : safe.sourceRelativePath;
  const displayPrefix = safe.relativePath === "." ? "" : safe.relativePath;
  const result = collectTextFiles(path.join(safe.sourceRoot, sourcePrefix), collectOptionsFromWorkspace(workspace, { maxEntries, includeRoots: [] }));
  return {
    type: "directory",
    path: safe.relativePath,
    fileCount: result.files.length,
    files: result.files.map((item: string) => displayPrefix ? `${displayPrefix}/${item}` : item),
    skipped: result.skipped.map((item: BridgeRecord) => ({ ...item, path: displayPrefix ? `${displayPrefix}/${item.path}` : item.path })),
    truncated: result.truncated
  };
}

function sha256Buffer(buffer: Buffer): string {
  return crypto.createHash("sha256").update(buffer).digest("hex");
}

function sha256Text(text: string): string {
  return crypto.createHash("sha256").update(String(text), "utf8").digest("hex");
}

export { relaiReadAsync };
