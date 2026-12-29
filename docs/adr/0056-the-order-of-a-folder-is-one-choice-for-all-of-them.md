# 56. The order of a folder is one choice for all of them

Date: 2026-12-29

## Status

Accepted. Changes what the settings' `order` meant since v0.11.

## Context

A folder was walked by name, by date or by size, chosen in the settings and
fixed when the folder opened. Each had one direction, so "the oldest first" and
"the smallest first" could not be asked for, and the date a file was created was
not among the choices. Changing the order meant opening the settings and then
the folder again.

Explorer remembers an order for each folder. That is a choice nobody can see
from outside: the same arrow key goes to the next name here and to the newest
file there.

## Decision

- An order is a key and a direction. The keys are the name, the date modified,
  the date created and the size. Each has the direction it is asked for in most
  often, and choosing a key starts from that: names from A, dates from the
  newest, sizes from the largest.
- There is one order for all folders. It is remembered across starts, and the
  place that changes it says so.
- It changes in the open window: `A` takes the next key and `Shift+A` turns the
  direction round, each naming the new order in a message; the count in the
  status line opens the whole choice; and the picture's menu has it too.
- The picture on screen stays where it is. What changes is its neighbours, and
  the count says its new place.
- Ties are settled by name, in the same direction whichever way the order runs,
  so a burst written within one second still walks in its own order.
- The settings file keeps `order` and gains `direction`. A file written before
  it has none, and is read as the direction the key had then.

## Consequences

- The listing is still never re-sorted by itself: a file whose date moves keeps
  its place until the order is chosen again.
- Two folders that want different orders need `A` pressed on the way between
  them. That is the price of an arrow key whose meaning does not depend on where
  the window is.
