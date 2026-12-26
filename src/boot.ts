// Primo passo: le impostazioni stanno in un file e servono, lingua compresa,
// prima di costruire il resto dell'interfaccia.
import "./style.css";
import { loadSettings } from "./settings";

// Se il file è danneggiato si parte con i valori iniziali: main propone la copia.
void loadSettings().catch(() => {}).then(() => import("./main"));
