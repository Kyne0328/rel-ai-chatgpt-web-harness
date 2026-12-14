// Unselected packages only. Both selected Linux installers remove this
// public Node entry; separate semantic-edit and LSP consumers keep their
// private native-anchor lookup in the intelligence service.
import { repositoryIntelligence } from './service.js';

export function inspectSymbol(workspace,config,args,context) {
  return repositoryIntelligence.codeInspect(workspace,config,args,{ signal:context.signal, watch:context.watch });
}
