# 58. The window answers a screen reader

Date: 2026-12-29

## Status

Accepted. Takes back the accessibility left out with egui-winit's default
features.

## Context

egui describes its widgets to AccessKit, which hands the description to Windows'
UI Automation. The feature had been switched off with the rest of egui-winit's
defaults, to keep the build small and the start short. While the toolbar was
made of words that cost a person with a screen reader the interface but left the
words themselves in the source of every button. A toolbar of drawings says
nothing at all without it.

## Decision

- The `accesskit` feature is on, and the window is given its adapter while it is
  still hidden, which is the only time Windows allows.
- Nothing is described until somebody asks. The adapter is a hook on the window;
  egui builds its tree from the first request on and stops when the reader goes.
- The tests read the interface through the same tree: a button is found by the
  name a screen reader would be told, and pressed where that says it is.

## Consequences

- The hook takes about two milliseconds of the start in a debug build, after the
  GPU is ready and before the picture is put up. The startup gate holds the order
  of the milestones as before.
- A name that is missing or wrong is a failing test rather than something only
  the person who needs it finds out.
- The photograph itself is described by its file name and nothing more.
