// Setup → the other tabs (setupEditing.tsx; the systems' cards have files of
// their own, run beside this one). `npm test`.
import { sweep } from "./setupEditing.tsx";

sweep("radios", "radios", 50);
sweep("recording", "recording", 50);
sweep("data", "data", 5);
sweep("access", "access", 1);
sweep("interfaces", "interfaces", 3);
sweep("plugins", "plugins", 50);
