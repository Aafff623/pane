import gear from "@phosphor-icons/core/assets/regular/gear-six.svg?raw";
import sliders from "@phosphor-icons/core/assets/regular/sliders-horizontal.svg?raw";
import refresh from "@phosphor-icons/core/assets/regular/arrows-clockwise.svg?raw";
import gauge from "@phosphor-icons/core/assets/regular/gauge.svg?raw";
import clock from "@phosphor-icons/core/assets/regular/clock.svg?raw";
import more from "@phosphor-icons/core/assets/bold/dots-three-bold.svg?raw";
import archive from "@phosphor-icons/core/assets/bold/archive-bold.svg?raw";
import check from "@phosphor-icons/core/assets/bold/check-bold.svg?raw";
import starFill from "@phosphor-icons/core/assets/fill/star-fill.svg?raw";
import externalLink from "@phosphor-icons/core/assets/regular/arrow-square-out.svg?raw";
import dotsSixVertical from "@phosphor-icons/core/assets/regular/dots-six-vertical.svg?raw";
import warning from "@phosphor-icons/core/assets/bold/warning-bold.svg?raw";
import minus from "@phosphor-icons/core/assets/bold/minus-bold.svg?raw";
import arrowsClockwise from "./assets/icons/arrows-clockwise-bold.svg?raw";
import shareNetwork from "./assets/icons/share-network-bold.svg?raw";
import star from "./assets/icons/star-bold.svg?raw";
import info from "./assets/icons/info-bold.svg?raw";
import question from "./assets/icons/question-bold.svg?raw";
import x from "./assets/icons/x-bold.svg?raw";
import caretUp from "./assets/icons/caret-up-bold.svg?raw";
import caretDown from "./assets/icons/caret-down-bold.svg?raw";
import lightning from "./assets/icons/lightning-bold.svg?raw";
import microphone from "./assets/icons/microphone-bold.svg?raw";
import circleNotch from "./assets/icons/circle-notch-bold.svg?raw";
import columns from "./assets/icons/columns-regular.svg?raw";
import rows from "./assets/icons/rows-bold.svg?raw";
import palette from "./assets/icons/palette-bold.svg?raw";
import key from "./assets/icons/key-bold.svg?raw";
import magnifyingGlass from "./assets/icons/magnifying-glass-bold.svg?raw";
import bell from "./assets/icons/bell-bold.svg?raw";
import shield from "./assets/icons/shield-bold.svg?raw";
import globe from "./assets/icons/globe-bold.svg?raw";
import keyboard from "./assets/icons/keyboard-bold.svg?raw";
import arrowUp from "./assets/icons/arrow-up-bold.svg?raw";
import copy from "./assets/icons/copy-bold.svg?raw";
import trash from "./assets/icons/trash-bold.svg?raw";
import eye from "./assets/icons/eye-bold.svg?raw";
import eyeSlash from "./assets/icons/eye-slash-bold.svg?raw";
import pencil from "./assets/icons/pencil-simple-bold.svg?raw";
import plus from "./assets/icons/plus-bold.svg?raw";
import lock from "./assets/icons/lock-bold.svg?raw";
import lockOpen from "./assets/icons/lock-open-bold.svg?raw";
import arrowLeft from "./assets/icons/arrow-left-regular.svg?raw";
import sun from "./assets/icons/sun-regular.svg?raw";
import moon from "./assets/icons/moon-regular.svg?raw";
import paintBrush from "./assets/icons/paint-brush-regular.svg?raw";
import arrowCounterClockwise from "./assets/icons/arrow-counter-clockwise-regular.svg?raw";
import checkCircle from "./assets/icons/check-circle-regular.svg?raw";
import pushPin from "./assets/icons/push-pin-bold.svg?raw";
import terminal from "./assets/icons/terminal-bold.svg?raw";
import chart from "./assets/icons/chart-bar-bold.svg?raw";

const ICONS = {
  gear, sliders, refresh, gauge, clock, more, archive, check, starFill, externalLink,
  dotsSixVertical, warning, minus,
  arrowsClockwise, shareNetwork, star, info, question, x, caretUp, caretDown, lightning,
  microphone, circleNotch, rows, palette, key, magnifyingGlass, bell, shield, globe,
  keyboard, arrowUp, copy, trash, eye, eyeSlash, pencil, plus, lock, lockOpen, arrowLeft,
  sun, moon, paintBrush, arrowCounterClockwise, checkCircle, columns, pushPin, terminal, chart,
} as const;

export type UiIconName = keyof typeof ICONS;

/** Inline Phosphor SVG with the current text color and a stable UI class. */
export function uiIcon(name: UiIconName, label?: string): string {
  const title = label ? ` aria-label="${label.replace(/"/g, "&quot;")}"` : " aria-hidden=\"true\"";
  return ICONS[name]
    .replace("<svg ", `<svg class="ui-icon" focusable="false"${title} `)
    .replace(/\s(width|height)="16"/g, "");
}
