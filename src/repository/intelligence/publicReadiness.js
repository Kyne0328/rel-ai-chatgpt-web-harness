// Unselected packages only. The registered no-path handler is physically
// replaced in selected Linux npm and Debian payloads.
import { privateDiagnosticReadiness } from './privateReadiness.js';

export async function inspectReadiness(workspace,config,args,context,observe) {
  const {facts,languageServers,...base} = await observe(context.signal);
  return { ...base, ...privateDiagnosticReadiness(facts), languageServers,
    intelligence:{mode:'native',primary:'relai-native',supporting:[],authority:'repository-structural',fallbackUsed:false} };
}
