import { importResourceModule } from './resource-path.js';

// Ordinary Windows packages keep this profile file under the Rust owner.
function createLegacyUpdateCheckStore(statePath) {
  const durable = importResourceModule('src/durableState.ts');
  return {
    read: () => durable.then(({ readJsonFileAsync }) =>
      readJsonFileAsync(statePath, { backup: true, fallback: {} })),
    async write(lastCheckAt) {
      const state = { lastCheckAt };
      const { writeJsonAtomicAsync } = await durable;
      await writeJsonAtomicAsync(statePath, state, { mode: 0o600, backup: true });
    }
  };
}

export { createLegacyUpdateCheckStore };
