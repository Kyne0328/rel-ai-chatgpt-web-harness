import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { stripTypeScriptTypes } from 'node:module';
import { parse, version as parserVersion } from 'acorn';

const JS = /\.(?:js|mjs|cjs)$/;
const TS = /\.(?:ts|tsx|mts|cts)$/;
const DECLARATION = /\.d\.(?:ts|mts|cts)$/;
const SUFFIX = '.runtime.js';
const NON_LITERAL_EXTERNAL = new Map([
  ['src/processManager.ts', {
    expression: 'pathToFileURL(candidate).href',
    functionSha256: 'bbcb386a1c18a655c55f5a7546c31cb0b168b415ae83b61dfd5a44c64a712319',
    fn: 'importNodePty'
  }],
  ['src/windowsProcessJob.ts', {
    expression: "new URL('lib/arguments/options.js', root).href",
    functionSha256: '9eadded2b63f1a8be6c9023eb8d5b5fbaad55fb2f1ad92f34982e44de4e00ccb',
    fn: 'execaNormalizer'
  }]
]);

function requireFact(value, message) {
  if (!value) throw new Error(`Packaged runtime TypeScript: ${message}`);
}

function literalText(node) {
  if (node?.type === 'Literal' && typeof node.value === 'string') return node.value;
  if (node?.type === 'TemplateLiteral' && node.expressions.length === 0) return node.quasis[0].value.cooked;
  return null;
}

function isImportMetaMember(node, property) {
  return node?.type === 'MemberExpression' && !node.computed && node.property.name === property
    && node.object?.type === 'MetaProperty' && node.object.meta.name === 'import'
    && node.object.property.name === 'meta';
}

function moduleReferences(source, name, add) {
  let ast;
  try {
    ast = parse(source, {
      ecmaVersion: 'latest', sourceType: name.endsWith('.cjs') ? 'script' : 'module', allowHashBang: true
    });
  } catch (error) {
    throw new Error(`Packaged runtime TypeScript: cannot parse ${name}: ${error.message}`, { cause: error });
  }
  function visit(node, enclosing = null) {
    if (!node || typeof node !== 'object') return;
    if (node.type === 'FunctionDeclaration') enclosing = node;
    if (node.type === 'ImportDeclaration' || node.type === 'ExportNamedDeclaration'
      || node.type === 'ExportAllDeclaration') {
      if (node.source) add(node.source);
    } else if (node.type === 'ImportExpression') {
      if (literalText(node.source) !== null) add(node.source);
      else {
        const known = NON_LITERAL_EXTERNAL.get(name);
        requireFact(known && enclosing?.id?.name === known.fn &&
          source.slice(node.source.start, node.source.end) === known.expression &&
          crypto.createHash('sha256').update(source.slice(enclosing.start, enclosing.end)
            .replaceAll('\r\n', '\n')).digest('hex') === known.functionSha256,
        `unresolved computed import in ${name} at offset ${node.start}`);
      }
    } else if (node.type === 'NewExpression' && node.callee.type === 'Identifier'
      && node.callee.name === 'URL' && isImportMetaMember(node.arguments[1], 'url')) {
      requireFact(literalText(node.arguments[0]) !== null,
        `unresolved relative module URL in ${name} at offset ${node.start}`);
      add(node.arguments[0]);
    } else if (node.type === 'CallExpression' && (isImportMetaMember(node.callee, 'resolve')
      || (node.callee.type === 'Identifier' && node.callee.name === 'require'))) {
      if (literalText(node.arguments[0]) !== null) add(node.arguments[0]);
      else throw new Error(`Packaged runtime TypeScript: unresolved module selector in ${name} at offset ${node.start}`);
    }
    for (const value of Object.values(node)) {
      if (Array.isArray(value)) {
        for (const child of value) if (child?.type) visit(child, enclosing);
      } else if (value?.type) visit(value, enclosing);
    }
  }
  visit(ast);
}

function compilePackagedRuntimeTypeScript(stagingRoot) {
  requireFact(parserVersion === '8.19.0', 'the lockfile-pinned Acorn parser is required');
  const root = fs.realpathSync(stagingRoot);
  const owned = new Set(['src', 'bin']);
  const excluded = new Set(['src/ui']);
  const modules = new Map();
  const manifests = [];
  function collect(directory) {
    const base = directory ? path.join(root, ...directory.split('/')) : root;
    for (const entry of fs.readdirSync(base, { withFileTypes: true })) {
      const relative = directory ? `${directory}/${entry.name}` : entry.name;
      if (relative.split('/').some(part => part === 'node_modules') || excluded.has(relative)) continue;
      requireFact(!entry.isSymbolicLink(), `unexpected runtime symlink ${relative}`);
      if (entry.isDirectory()) collect(relative);
      else if (entry.isFile() && !DECLARATION.test(relative)) {
        const file = path.join(base, entry.name);
        if (JS.test(relative) || TS.test(relative)) modules.set(relative, file);
        if (entry.name === 'package.json') manifests.push([relative, file]);
      }
    }
  }
  for (const directory of owned) {
    const file = path.join(root, directory);
    if (!fs.existsSync(file)) continue;
    requireFact(fs.lstatSync(file).isDirectory() && fs.realpathSync(file) === file,
      `runtime directory is not a plain staging directory: ${directory}`);
    collect(directory);
  }

  const outputs = new Map();
  for (const name of modules.keys()) {
    if (!TS.test(name)) continue;
    requireFact(name.endsWith('.ts'), `unsupported runtime TypeScript extension: ${name}`);
    const output = name.slice(0, -3) + SUFFIX;
    requireFact(!fs.existsSync(path.join(root, output)), `emitted module would collide with ${output}`);
    outputs.set(name, output);
  }
  const changes = new Map();
  let rewrittenEdges = 0;

  function rewrittenLiteral(value, name, { wildcard = false, declaration = false } = {}) {
    const [filename, suffix = ''] = value.match(/^([^?#]*)([?#][\s\S]*)?$/u)?.slice(1) || [];
    if (!filename) return value;
    const isRelative = /^(?:\.\.\/|\.\/)/u.test(filename);
    const target = path.posix.normalize(path.posix.join(path.posix.dirname(name), filename));
    if (!TS.test(filename)) {
      if (isRelative && filename.includes('%')) {
        requireFact(!TS.test(decodeURIComponent(filename)),
          `encoded TypeScript module selector ${JSON.stringify(value)} in ${name}`);
      }
      if (isRelative && !path.posix.extname(filename) &&
        (outputs.has(target + '.ts') || outputs.has(path.posix.join(target, 'index.ts')))) {
        throw new Error(`Packaged runtime TypeScript: extensionless TypeScript module selector ${value} in ${name}`);
      }
      if (isRelative && filename.endsWith('.js') && !modules.has(target) && outputs.has(target.slice(0, -3) + '.ts')) {
        throw new Error(`Packaged runtime TypeScript: missing JavaScript sibling ${value} in ${name}`);
      }
      return value;
    }
    if (declaration && DECLARATION.test(filename)) return value;
    requireFact(!filename.includes('%') && !filename.includes('\\') && isRelative,
      `unproven TypeScript module selector ${JSON.stringify(value)} in ${name}`);
    let output = outputs.get(target);
    if (wildcard && !output && target.endsWith('/*.ts') && target.indexOf('*') === target.length - 4) {
      const prefix = target.slice(0, -4);
      requireFact([...outputs.keys()].some(key => path.posix.dirname(key) + '/' === prefix),
        `TypeScript export pattern has no emitted modules: ${value} in ${name}`);
      output = target.slice(0, -3) + SUFFIX;
    }
    requireFact(output, `missing staged TypeScript module ${JSON.stringify(value)} in ${name}`);
    rewrittenEdges++;
    return filename.slice(0, -3) + SUFFIX + suffix;
  }

  for (const [name, file] of modules) {
    let source = fs.readFileSync(file, 'utf8');
    if (outputs.has(name)) {
      try { source = stripTypeScriptTypes(source, { mode: 'strip' }); }
      catch (error) {
        throw new Error(`Packaged runtime TypeScript: cannot emit ${name}: ${error.message}`, { cause: error });
      }
    }
    const edits = new Map();
    moduleReferences(source, name, node => {
      const value = literalText(node);
      requireFact(value !== null, `nonliteral runtime module reference in ${name}`);
      const replacement = rewrittenLiteral(value, name);
      if (value !== replacement) edits.set(node.start, [node.end, JSON.stringify(replacement)]);
    });
    if (!outputs.has(name) && !edits.size) continue;
    for (const [start, [end, replacement]] of [...edits].sort(([a], [b]) => b - a)) {
      source = source.slice(0, start) + replacement + source.slice(end);
    }
    changes.set(outputs.get(name) ? path.join(root, outputs.get(name)) : file, {
      source, original: file, generated: outputs.has(name)
    });
  }

  const exportChanges = [];
  for (const [name, file] of manifests) {
    const original = fs.readFileSync(file, 'utf8');
    const data = JSON.parse(original);
    let changed = false;
    function edit(value, key) {
      if (typeof value === 'string') {
        if (key === 'types' || key === 'typings') return value;
        const relative = value.includes('.ts') && !value.startsWith('.') && (key === 'main' || key === 'bin')
          ? `./${value}` : value;
        const replacement = rewrittenLiteral(relative, name, { wildcard: true, declaration: true });
        if (relative !== replacement) changed = true;
        return relative !== replacement ? replacement : value;
      }
      if (Array.isArray(value)) return value.map(child => edit(child, key));
      if (value && typeof value === 'object') {
        return Object.fromEntries(Object.entries(value).map(([childKey, child]) => [childKey, edit(child, childKey)]));
      }
      return value;
    }
    for (const key of ['exports', 'imports', 'main', 'bin']) {
      if (Object.hasOwn(data, key)) data[key] = edit(data[key], key);
    }
    if (changed) exportChanges.push([file, `${JSON.stringify(data, null, 2)}\n`]);
  }

  // Complete every parse and resolve every edge before making any changes to
  // the private staging tree. The source checkout is never an output target.
  for (const [file, { source, original, generated }] of changes) {
    fs.writeFileSync(file, source, {
      flag: generated ? 'wx' : 'w', mode: fs.statSync(original).mode & 0o777
    });
  }
  for (const [file, contents] of exportChanges) fs.writeFileSync(file, contents);
  for (const name of outputs.keys()) fs.unlinkSync(modules.get(name));
  return { compiledModules: outputs.size, rewrittenEdges };
}

export { compilePackagedRuntimeTypeScript };
