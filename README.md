# qv (QuickestViewer)

Ein minimalistischer, extrem schneller Bildbetrachter für Windows, entwickelt in Rust. `qv` ist darauf ausgelegt, Bilder ohne Verzögerung zu öffnen und eine flüssige Navigation durch große Ordnerstrukturen zu ermöglichen.

## Features

*   **Performance:** Nutzt Direct2D für hardwarebeschleunigtes Rendering und das Windows Imaging Component (WIC) für schnelles Dekodieren.
*   **Minimalismus:** Keine komplexen Menüs oder Overlays. Der Fokus liegt rein auf dem Bild.
*   **Navigation:**
    *   `Links` / `Rechts`: Durch Bilder im aktuellen Ordner blättern.
    *   `R` / `Umschalt+R`: Bild im bzw. gegen den Uhrzeigersinn drehen (nur in der laufenden Sitzung).
    *   `Mausrad`: Stufenloser Zoom.
    *   `Linksklick + Ziehen`: Panning (Verschieben) des Bildes.
    *   `F`: Bild an das Fenster anpassen (Reset Fit).
    *   `B`: Ein- und Ausblenden eines Dateibaum-Panels (Explorer-Ansicht) zur schnellen Navigation im Dateisystem.
*   **Dateiformate:** Unterstützt gängige Formate wie `jpg`, `jpeg` und `png`.
*   **Native Integration:** Nutzt native Windows-Controls (TreeView) und Win32-APIs für geringsten Overhead.

## Installation / Build

Da `qv` in Rust geschrieben ist, wird der Rust-Compiler benötigt.

```bash
cargo build --release
```

Die fertige EXE befindet sich anschließend in `target/release/qv.exe`.

## Nutzung

Einfach eine Bilddatei mit `qv.exe` öffnen oder per Kommandozeile übergeben:

```bash
qv.exe "C:\Pfad\zu\deinem\Bild.jpg"
```
