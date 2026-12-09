import { invoke } from '@tauri-apps/api/core'
import * as dialog from '@tauri-apps/plugin-dialog'
import * as fs from '@tauri-apps/plugin-fs'
import { motion } from 'framer-motion'
import { Download, FolderOpen, Pause, Play } from 'lucide-react'
import { type RefObject, useCallback, useEffect, useRef, useState } from 'react'
import { toast } from 'sonner'
import { m } from '~/paraglide/messages.js'
import { Button } from '~/components/ui/button'
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from '~/components/ui/dropdown-menu'
import { PlaybackRateButton } from '~/components/playback-rate-button'
import { Tooltip, TooltipContent, TooltipTrigger } from '~/components/ui/tooltip'
import { usePlaybackRate } from '~/lib/playback-rate'
import { MissingMedia } from '~/lib/tyto/media-missing'
import { isVideoPath } from '~/lib/tyto/media-path'
import { createPlayerMedia, releasePlayerMedia } from '~/lib/tyto/player-media'
import { VideoThumb } from '~/lib/tyto/video-pane'
import { syncVideoWindow, VIDEO_SEEK_EVENT, VIDEO_TOGGLE_EVENT } from '~/lib/tyto/video-window'
import { listen } from '@tauri-apps/api/event'
import { PlayerClock, ReplicaTimeline } from '~/lib/tyto/replica-timeline'
import type { NamedPath } from '~/lib/types'
import type { Job } from '../hooks/use-transcribe-queue'

/**
 * Fired on `window` with `{ seconds }` to move this player, so anything on screen (a transcript
 * timestamp, for one) can seek without a handle on the audio element.
 */
export const PLAYER_SEEK_EVENT = 'vibe:player-seek'

/**
 * Fired on `window` with `{ seconds, playing }` while the media plays (and on every seek, play and
 * pause) so the transcript can follow along without owning the audio element.
 */
export const PLAYER_TIME_EVENT = 'vibe:player-time'

/** Fired on `window` to play/pause from elsewhere — the transcript's spacebar shortcut. */
export const PLAYER_TOGGLE_EVENT = 'vibe:player-toggle'

export interface PlayerTimeDetail {
	seconds: number
	playing: boolean
}

/** Containing folder of a path, for both posix and windows separators. */
function dirname(path: string) {
	const index = Math.max(path.lastIndexOf('/'), path.lastIndexOf('\\'))
	return index > 0 ? path.slice(0, index) : path
}

function basename(path: string) {
	return path.slice(Math.max(path.lastIndexOf('/'), path.lastIndexOf('\\')) + 1)
}

function extension(path: string) {
	const name = path.slice(Math.max(path.lastIndexOf('/'), path.lastIndexOf('\\')) + 1)
	const dot = name.lastIndexOf('.')
	return dot > 0 ? name.slice(dot + 1) : ''
}

export default function PlayerBar({ job }: { job: Job }) {
	// An <audio> for sound, a <video> the video pane shows for video (lib/tyto/player-media).
	const audioRef = useRef<HTMLMediaElement | null>(null)
	const [playing, setPlaying] = useState(false)
	const [currentTime, setCurrentTime] = useState(0)
	const [duration, setDuration] = useState(Number.NaN)

	const sourcePath = job.path
	const seekable = Number.isFinite(duration) && duration > 0
	// Video is referenced where it lies, so it can go missing; the player stands aside until it is
	// located. Only a definite "no" counts: a failed check keeps the player.
	const [missingPath, setMissingPath] = useState<string | null>(null)
	const missing = missingPath === sourcePath
	useEffect(() => {
		let alive = true
		void (async () => {
			try {
				const present = await fs.exists(sourcePath)
				if (alive && present === false) setMissingPath(sourcePath)
			} catch {
				/* unknown: keep the player */
			}
		})()
		return () => {
			alive = false
		}
	}, [sourcePath])

	// The transcript highlights the line being spoken; it reads the position from these events.
	const broadcast = useCallback((seconds: number, isPlaying: boolean) => {
		window.dispatchEvent(new CustomEvent<PlayerTimeDetail>(PLAYER_TIME_EVENT, { detail: { seconds, playing: isPlaying } }))
		// The video window, when open, follows the same position (it throttles itself).
		syncVideoWindow({ seconds, playing: isPlaying, rate: audioRef.current?.playbackRate ?? 1 })
	}, [])

	// One media element per source: switching files stops playback and swaps the stream.
	useEffect(() => {
		const audio = createPlayerMedia(sourcePath)
		audioRef.current = audio
		setPlaying(false)
		setCurrentTime(0)
		setDuration(Number.NaN)
		broadcast(0, false)

		const onTime = () => {
			setCurrentTime(audio.currentTime)
			broadcast(audio.currentTime, !audio.paused)
		}
		const onMetadata = () => setDuration(audio.duration)
		const onPlay = () => {
			setPlaying(true)
			broadcast(audio.currentTime, true)
		}
		const onPause = () => {
			setPlaying(false)
			broadcast(audio.currentTime, false)
		}
		const onEnded = () => {
			setPlaying(false)
			setCurrentTime(0)
			broadcast(0, false)
		}

		audio.addEventListener('timeupdate', onTime)
		audio.addEventListener('loadedmetadata', onMetadata)
		audio.addEventListener('durationchange', onMetadata)
		audio.addEventListener('play', onPlay)
		audio.addEventListener('pause', onPause)
		audio.addEventListener('ended', onEnded)

		return () => {
			audio.removeEventListener('timeupdate', onTime)
			audio.removeEventListener('loadedmetadata', onMetadata)
			audio.removeEventListener('durationchange', onMetadata)
			audio.removeEventListener('play', onPlay)
			audio.removeEventListener('pause', onPause)
			audio.removeEventListener('ended', onEnded)
			releasePlayerMedia(audio)
			if (audioRef.current === audio) audioRef.current = null
		}
	}, [broadcast, sourcePath])
	const { playbackRate, cyclePlaybackRate } = usePlaybackRate(audioRef as RefObject<HTMLAudioElement | null>, sourcePath)

	// `timeupdate` only fires ~4x/second which makes the fill step visibly; while playing, the
	// position is sampled every animation frame instead so the bar glides.
	useEffect(() => {
		if (!playing) return
		let frame = 0
		const tick = () => {
			const audio = audioRef.current
			if (audio) {
				setCurrentTime(audio.currentTime)
				broadcast(audio.currentTime, true)
			}
			frame = requestAnimationFrame(tick)
		}
		frame = requestAnimationFrame(tick)
		return () => cancelAnimationFrame(frame)
	}, [playing])

	const toggle = useCallback(() => {
		const audio = audioRef.current
		if (!audio) return
		if (audio.paused) void audio.play().catch(() => setPlaying(false))
		else audio.pause()
	}, [])

	const seekTo = useCallback(
		(seconds: number) => {
			const audio = audioRef.current
			if (!audio || !seekable) return
			const next = Math.min(Math.max(seconds, 0), duration)
			audio.currentTime = next
			setCurrentTime(next)
			broadcast(next, !audio.paused)
		},
		[broadcast, duration, seekable],
	)

	// Seek requests from elsewhere in the window (transcript timestamps). Read straight off the
	// element so the handler never goes stale, and no-op while there is nothing to seek yet.
	useEffect(() => {
		const onSeekRequest = (event: Event) => {
			const seconds = (event as CustomEvent<{ seconds?: number }>).detail?.seconds
			const audio = audioRef.current
			if (!audio || typeof seconds !== 'number' || !Number.isFinite(seconds)) return
			const limit = Number.isFinite(audio.duration) && audio.duration > 0 ? audio.duration : Number.POSITIVE_INFINITY
			const next = Math.min(Math.max(seconds, 0), limit)
			try {
				audio.currentTime = next
			} catch {
				// The media has no seekable range yet; nothing to do.
				return
			}
			setCurrentTime(next)
			broadcast(next, true)
			if (audio.paused) void audio.play().catch(() => setPlaying(false))
		}
		window.addEventListener(PLAYER_SEEK_EVENT, onSeekRequest)
		window.addEventListener(PLAYER_TOGGLE_EVENT, toggle)
		return () => {
			window.removeEventListener(PLAYER_SEEK_EVENT, onSeekRequest)
			window.removeEventListener(PLAYER_TOGGLE_EVENT, toggle)
		}
	}, [broadcast, toggle])

	// A click on the picture in the video window plays or pauses here, where the sound is.
	useEffect(() => {
		const unlisten = listen(VIDEO_TOGGLE_EVENT, toggle)
		return () => {
			void unlisten.then((dispose) => dispose()).catch(() => {})
		}
	}, [toggle])

	// The slider in the video window moves this player; the copy there follows it back.
	useEffect(() => {
		const unlisten = listen<{ seconds: number }>(VIDEO_SEEK_EVENT, ({ payload }) => {
			if (Number.isFinite(payload?.seconds)) window.dispatchEvent(new CustomEvent(PLAYER_SEEK_EVENT, { detail: { seconds: payload.seconds } }))
		})
		return () => {
			void unlisten.then((dispose) => dispose()).catch(() => {})
		}
	}, [])

	async function revealInFolder() {
		try {
			await invoke('open_path', { path: dirname(sourcePath) })
		} catch {
			toast.error(m.couldNotOpenFolder(), { position: 'bottom-center' })
		}
	}

	async function saveACopy() {
		const ext = extension(sourcePath)
		try {
			let defaultPath = sourcePath
			try {
				const suggested = await invoke<NamedPath>('get_save_path', { srcPath: sourcePath, targetExt: ext })
				defaultPath = suggested.path
			} catch {
				// Falling back to the source path as the dialog suggestion is fine.
			}
			const target = await dialog.save({
				filters: ext ? [{ name: '', extensions: [ext] }] : undefined,
				canCreateDirectories: true,
				defaultPath,
			})
			if (!target) return
			await fs.copyFile(sourcePath, target)
			toast.success(m.saveSuccess(), {
				description: job.name,
				position: 'bottom-center',
				action: { label: m.findHere(), onClick: () => void invoke('open_path', { path: dirname(target) }) },
			})
		} catch {
			toast.error(m.audioCopyUnavailable(), { position: 'bottom-center' })
		}
	}

	/** A video's sound alone, as .m4a: for a recording of a call, the sound is often all that is wanted. */
	async function saveAudioOnly() {
		let defaultPath: string | undefined
		try {
			defaultPath = (await invoke<NamedPath>('get_save_path', { srcPath: sourcePath, targetExt: 'm4a' })).path
		} catch {
			// The dialog opens without a suggestion then.
		}
		const target = await dialog.save({ filters: [{ name: 'M4A', extensions: ['m4a'] }], canCreateDirectories: true, defaultPath })
		if (!target) return
		const id = toast.loading(m.tytoSavingAudio(), { description: job.name, position: 'bottom-center' })
		try {
			await invoke('save_audio_only', { source: sourcePath, target })
			toast.success(m.saveSuccess(), {
				id,
				description: job.name,
				position: 'bottom-center',
				action: { label: m.findHere(), onClick: () => void invoke('open_path', { path: dirname(target) }) },
			})
		} catch (error) {
			console.warn('failed to save the audio:', error)
			toast.error(m.tytoSaveAudioFailed(), { id, description: job.name, position: 'bottom-center' })
		}
	}

	return (
		<motion.div
			initial={{ opacity: 0, y: 12 }}
			animate={{ opacity: 1, y: 0 }}
			transition={{ duration: 0.2, ease: 'easeOut' }}
			className="tyto-bar tyto-player sticky bottom-0 z-10">
			{/* Transport controls read left-to-right in every locale, like the timeline they drive. */}
			{missing ? (
				<MissingMedia job={job} />
			) : (
				<div dir="ltr" className="flex min-w-0 flex-1 items-center gap-3">
					{/* A video without its column (narrow window or hidden) sits here as a thumbnail. */}
					<VideoThumb path={sourcePath} title={job.name} />
					<Button iconOnly size="md" onClick={toggle} aria-label={playing ? m.pause() : m.play()} className="h-8 w-8 shrink-0">
						{playing ? <Pause className="fill-current" /> : <Play className="fill-current" />}
					</Button>
					<PlayerClock currentTime={currentTime} duration={duration} />
					<ReplicaTimeline segments={job.segments} duration={duration} currentTime={currentTime} seekable={seekable} onSeek={seekTo} onToggle={toggle} />
				</div>
			)}

			{!missing && <PlaybackRateButton playbackRate={playbackRate} onCycle={cyclePlaybackRate} />}

			<Tooltip>
				<TooltipTrigger asChild>
					<Button variant="ghost" size="sm" iconOnly onClick={() => void revealInFolder()} aria-label={m.showInFolder()} className="shrink-0">
						<FolderOpen />
					</Button>
				</TooltipTrigger>
				{/* The loaded file, so it is clear which folder will open. */}
				<TooltipContent side="top">{basename(sourcePath)}</TooltipContent>
			</Tooltip>

			{!missing && !isVideoPath(sourcePath) && (
				<Tooltip>
					<TooltipTrigger asChild>
						<Button variant="ghost" size="iconSm" onClick={() => void saveACopy()} aria-label={m.save()} className="shrink-0">
							<Download className="h-4 w-4" />
						</Button>
					</TooltipTrigger>
					<TooltipContent side="top">{m.save()}</TooltipContent>
				</Tooltip>
			)}

			{/* A video is saved whole or as its sound alone. */}
			{!missing && isVideoPath(sourcePath) && (
				<DropdownMenu>
					<Tooltip>
						<TooltipTrigger asChild>
							<DropdownMenuTrigger asChild>
								<Button variant="ghost" size="iconSm" aria-label={m.save()} className="shrink-0">
									<Download className="h-4 w-4" />
								</Button>
							</DropdownMenuTrigger>
						</TooltipTrigger>
						<TooltipContent side="top">{m.save()}</TooltipContent>
					</Tooltip>
					<DropdownMenuContent align="end" side="top">
						<DropdownMenuItem onSelect={() => void saveACopy()}>{m.tytoSaveVideo()}</DropdownMenuItem>
						<DropdownMenuItem onSelect={() => void saveAudioOnly()}>{m.tytoSaveAudioOnly()}</DropdownMenuItem>
					</DropdownMenuContent>
				</DropdownMenu>
			)}
		</motion.div>
	)
}
