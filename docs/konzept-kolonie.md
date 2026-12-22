# Konzept: Spielmodus „Kolonie“

Stand: 11.12.2026, Entwurf

Ein dritter Modus neben „Gefecht“ und „Kampagne“. Man landet auf Nova, baut in Ruhe eine Kolonie
auf und verteidigt sie gegen Wellen, die mit jeder Halkyon-Finsternis stärker werden. Das Spiel
bleibt ein Browserspiel: Bewohner werden als Zahlen gerechnet, nicht einzeln simuliert.

## Spielablauf

1. **Landung.** Das Landungsschiff setzt auf, daraus wird das Hauptquartier. Zum Start gibt es
   20 Kolonisten, etwas Ferrit und ein Notkraftwerk im HQ.
2. **Ruhige Aufbauzeit.** Bis zur ersten Finsternis (jetzt nach 200 s, im Kolonie-Modus länger,
   etwa 6 Minuten) gibt es keine Angriffe. Man baut Wohnraum, Energie und die erste Verteidigung.
3. **Wellen.** Bei jeder Finsternis (alle 5 Minuten) greift VAAR an. Jede Welle ist größer als die
   vorige. Vorher warnt ein Countdown im HUD.
4. **Wieder Aufbau.** Zwischen den Wellen wächst die Kolonie, wenn sie gut versorgt ist.

**Ziel:** 10 Wellen überstehen, oder den Funkmast zur Erde fertigbauen. Den kennt man schon aus
der Kampagne. Er braucht lange und viel Energie und wird so zum Ziel für das späte Spiel.

**Verloren:** HQ zerstört oder keine Kolonisten mehr.

## Neue Größen

| Größe | Woher | Wofür |
|---|---|---|
| **Kolonisten** | wachsen, wenn Wohnraum frei und die Versorgung gut ist | arbeiten in Gebäuden; ohne Arbeiter läuft ein Gebäude nur halb |
| **Wohnraum** | Wohnmodule | Obergrenze für Kolonisten |
| **Energie** | Kraftwerk, Solarfeld (liefert in der Finsternis nichts) | jedes Gebäude braucht Energie; bei Mangel wird alles langsamer |
| **Versorgung** | Gewächshaus (Nahrung und Sauerstoff zusammen) | bei Mangel wächst die Kolonie nicht und Kolonisten verlassen sie |

Bewohner sind nur Zahlen pro Kolonie, keine Figuren auf der Karte. Das spart Speicher und
Rechenzeit, was im Browser zählt (siehe Safari-Erfahrung in 0.2).

Ferrit und Plasma bleiben wie bisher. Sammler und Raffinerie funktionieren unverändert.

## Neue Gebäude

| Gebäude | Kosten (Vorschlag) | Wirkung |
|---|---|---|
| **Wohnmodul** | 80 F | +10 Wohnraum, braucht 2 Energie |
| **Kraftwerk** | 150 F / 30 P | +20 Energie, braucht 5 Arbeiter |
| **Solarfeld** | 60 F | +6 Energie, in der Finsternis 0 |
| **Gewächshaus** | 100 F | versorgt 15 Kolonisten, braucht 3 Arbeiter und 3 Energie |
| **Labor** (Stufe 2) | 200 F / 80 P | Forschung, siehe unten |
| **Funkmast** (Siegziel) | 600 F / 300 P | baut sehr lange, braucht 40 Energie |

Die vorhandenen Gebäude (Raffinerie, Fabrik, Türme, Mauer, Tor) brauchen im Kolonie-Modus
ebenfalls Arbeiter und Energie. Türme ohne Energie schießen langsamer, damit Energie in der
Verteidigung zählt.

## Gegner

VAAR greift an, die vorhandene KI mit ihrem Gedächtnis. Im Kolonie-Modus baut VAAR keine
eigene Basis auf der Karte. Die Wellen kommen vom Kartenrand, Größe und Zusammensetzung steigen
mit jeder Welle. VAAR lernt weiter, etwa welche Flanke man schlecht schützt.

Eine eigene Alien-Fraktion wäre später möglich, braucht aber neue Modelle, Klänge und KI. Für den
Anfang ist VAAR deutlich günstiger.

## Technik

- **Karte:** Die jetzige Karte ist 140 × 140 m. Für eine Kolonie ist das eng. Vorschlag: eine
  eigene, größere Karte (etwa 220 × 220 m). Vorher Speicher und Bildrate prüfen, vor allem in
  Safari.
- **Spielstand:** Eine Kolonie-Partie dauert 45–60 Minuten. Man braucht Speichern und Laden. Der
  Spielstand ist höchstens einige zehn KB groß, deshalb reicht localStorage (statt IndexedDB wie zuerst
  geplant). Gespeichert werden Gebäude, Einheiten, Felder, Vorräte, Statistik, Kolonie-Werte und
  die Spielzeit; seit Format 7 auch das erkundete Gelände. Befehle und Pfade nicht. Speichern geht nur zwischen den Wellen (von Hand
  im Pausemenü und automatisch nach jeder Finsternis), damit Laden keine Welle auflöst.
- **Nur Einzelspieler.** Das Duell bleibt wie es ist.
- **Leistung:** Die Kolonie-Werte werden einmal pro Sekunde neu berechnet, nicht in jedem Bild.

## Bauschritte

1. **Modus-Grundgerüst:** Knopf „Kolonie“ im Hauptmenü, eigene Partie-Einstellungen, Wellen an
   die Finsternis gekoppelt, Countdown im HUD. Mit vorhandenen Gebäuden spielbar.
2. **Kolonisten, Wohnraum, Energie:** neue Werte im HUD, Wohnmodul, Kraftwerk, Solarfeld.
   Gebäude ohne Arbeiter oder Energie arbeiten langsamer.
3. **Versorgung und Wachstum:** Gewächshaus, Wachstum und Abwanderung.
4. **Ziel und Ende:** Funkmast als Siegziel, Wellenzähler, Endbildschirm mit Statistik.
5. **Speichern und Laden** (localStorage, `game/src/save.rs`).
6. **Größere Karte:** erledigt über die Kartengrößen Klein (140 m), Mittel (210 m) und Groß
   (280 m). Die Kolonie spielt ohne eigene Wahl auf Mittel. Groß mit 150 Gebäuden und 130
   Einheiten aus einem Spielstand läuft im Browser.
7. **Später:** Labor mit Forschungsbaum (erledigt, `game/src/research.rs`: sechs Vorhaben,
   zwei davon mit Voraussetzung), Zufriedenheit (erledigt: Wohnraum, Versorgung, Energie,
   Fortschritt und Verluste bestimmen sie; sie wirkt auf Leistung, Zuzug und Abwanderung),
   eigene Alien-Fraktion (erster Schritt erledigt: Wahl im Menü „Gegner in der Kolonie",
   Schwärmer, Speier und Koloss mit eigenen Modellen, Effekten und Klängen; ohne Basis, Wellen
   bei jeder Finsternis aus Alien-Nestern. Die Nester werden von Schwärmern bewacht und wachsen nach
   jeder Finsternis; jedes zerstörte Nest macht die Wellen kleiner. Ab der vierten Finsternis
   kommen Graber dazu: Sie graben sich ein, ziehen unter Mauern hindurch und tauchen an den
   inneren Gebäuden auf. Nur ein Radar ortet sie vorher, mit Staubspur und Punkt auf der Minikarte).

Nach Schritt 1 und nach Schritt 3 jeweils selbst spielen und die Balance prüfen, bevor es
weitergeht. Jeder Schritt bekommt Tests für die neuen Regeln, wie bisher in `sim_tests.rs`.

## Offene Fragen

- ~~Soll VAAR im Kolonie-Modus der Gegner sein, oder eine neue Alien-Fraktion?~~ Beides, als
  Wahl im Hauptmenü.
- ~~Siegziel: Wellen überstehen, Funkmast, oder beides als Wahl?~~ Beides: Wer zuerst eines
  erreicht, gewinnt.
- ~~Größere Karte gleich zu Beginn oder erst später?~~ Mittel als Standard der Kolonie.
