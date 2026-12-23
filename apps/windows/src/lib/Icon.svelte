<script lang="ts">
  // One icon system: Hugeicons free (MIT). Named imports only, so unused icons are tree-shaken.
  // Names are the app's own; each maps to the icon Limusic v1.5.0 uses for the same job where it has one.
  import { HugeiconsIcon } from "@hugeicons/svelte";
  import {
    Home01Icon, Search01Icon, LibraryIcon, FavouriteIcon, LeftToRightListBulletIcon, Queue01Icon, Settings02Icon,
    ArrowLeft01Icon, ArrowRight01Icon, Menu01Icon, Add01Icon, ShuffleIcon, PreviousIcon, NextIcon, PlayIcon, PauseIcon,
    RepeatIcon, RepeatOne01Icon, VolumeHighIcon, VolumeMute02Icon, FullScreenIcon, MoreHorizontalIcon,
    Link04Icon, DragDropVerticalIcon, ArrowUp01Icon, ArrowDown01Icon, Cancel01Icon, Playlist03Icon, Mic01Icon,
    ArrowExpandDiagonal01Icon, ArrowExpand01Icon, PinIcon, PinOffIcon, Video01Icon, SquareArrowShrink02Icon, DashboardSpeed01Icon, Chart02Icon, MinusSignIcon, UserIcon, MusicNote03Icon, Refresh03Icon, FolderAudioIcon,
    BookHeadphonesIcon, GoBackward10SecIcon, GoForward30SecIcon, Download04Icon, CheckmarkCircle02Icon, Tick02Icon, Moon02Icon,
  } from "@hugeicons/core-free-icons";
  const P: Record<string, any> = {
    home: Home01Icon, link: Link04Icon, search: Search01Icon, library: LibraryIcon, heart: FavouriteIcon, list: LeftToRightListBulletIcon,
    queue: Queue01Icon, settings: Settings02Icon, back: ArrowLeft01Icon, forward: ArrowRight01Icon, menu: Menu01Icon,
    plus: Add01Icon, shuffle: ShuffleIcon, prev: PreviousIcon, next: NextIcon, play: PlayIcon, pause: PauseIcon,
    repeat: RepeatIcon, repeat1: RepeatOne01Icon, volume: VolumeHighIcon, mute: VolumeMute02Icon, theater: FullScreenIcon,
    more: MoreHorizontalIcon, grip: DragDropVerticalIcon, up: ArrowUp01Icon, down: ArrowDown01Icon, playnext: Playlist03Icon,
    close: Cancel01Icon, lyrics: Mic01Icon, chevron: ArrowDown01Icon, mini: ArrowExpandDiagonal01Icon, expand: ArrowExpand01Icon,
    pin: PinIcon, pinoff: PinOffIcon, video: Video01Icon, shrink: SquareArrowShrink02Icon,
    speed: DashboardSpeed01Icon, minus: MinusSignIcon, person: UserIcon, note: MusicNote03Icon, refresh: Refresh03Icon, stats: Chart02Icon, folder: FolderAudioIcon,
    book: BookHeadphonesIcon, back10: GoBackward10SecIcon, on30: GoForward30SecIcon, download: Download04Icon, kept: CheckmarkCircle02Icon, check: Tick02Icon, sleep: Moon02Icon,
  };
  const FILLED = new Set(["play", "prev", "next", "pause"]);
  let { name, size = 20, filled = false }: { name: string; size?: number; filled?: boolean } = $props();
  const fill = $derived(filled || FILLED.has(name));
</script>

<!-- The installed Hugeicons action reads its path only at mount. Keep the glyph in sync with the label. -->
{#key name}
  <HugeiconsIcon icon={P[name] ?? MoreHorizontalIcon} {size} strokeWidth={2} class={fill ? "fill-current" : ""} />
{/key}
