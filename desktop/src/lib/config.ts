export const aboutURL = 'https://github.com/des-e/tyto#readme'
export const repoURL = 'https://github.com/des-e/tyto'
/** The project Tyto is forked from (MIT); credited in Settings. */
export const upstreamURL = 'https://github.com/thewh1teagle/vibe'
/**
 * Release notes. With a version it opens that release, otherwise the whole list —
 * the page falls back to English for a release this locale has not translated.
 */
export const changelogURL = (version?: string) => `https://github.com/des-e/tyto/releases${version ? `/tag/v${version}` : ''}`
export const privacyPolicyURL = 'https://github.com/des-e/tyto/blob/main/PRIVACY.md'
export const storeFilename = 'app_config.json'

/** What the catalog knows about a finished download, beyond the bytes themselves. */
export interface ModelIntegrity {
	/** Exact size in bytes of the published artifact. */
	size?: number
	/** Lowercase hex SHA-256 of the published artifact. */
	sha256?: string
}

/** One downloadable model. Only catalog entries carry integrity metadata — a URL the user pastes
 * into settings or opens with `vibe://download/?url=` never does, and falls back to the size and
 * magic-byte checks the backend runs on every download. */
export interface ModelDownload extends ModelIntegrity {
	url: string
}

/** Models live in their own release of the public page. It is never marked «latest»: the updater reads that one. */
const MODELS_URL = `${repoURL}/releases/download/models-1`
export const modelUrl = (file: string) => `${MODELS_URL}/${file}`

/**
 * Diarization runs NVIDIA Nemotron 3 Diarization on ggml (`server/crates/diarize-rs/src/nemotron`): up to 8
 * speakers where Sortformer had 4, and on our calls it no longer splits one person in two. A GGUF Tyto builds
 * from the Hugging Face weights with `diarize-rs/scripts/convert_nemotron.py`, linear weights Q8_0 — against
 * PyTorch on a 22-minute call that changes 0.01 % of the speaker decisions.
 *
 * Converted from `nvidia/Nemotron-3-Diarization` (OpenMDW-1.1).
 *
 * Anyone upgrading still has the Sortformer GGUF in their models folder; it is listed with the legacy files
 * below, so it stays out of the model list, and the gate finds this file missing and offers the download.
 */
export const diarizeModelFilename = 'nemotron-3-diarization.q8_0.gguf'
export const diarizeModelUrl = modelUrl(diarizeModelFilename)
export const diarizeModelIntegrity: ModelIntegrity = {
	size: 106064768,
	sha256: '72c1a2d42bdad5509c599ab78e4b928c527a4cdcdd1a97f22dfe79413faff099',
}
export const vadModelFilename = 'ggml-silero-v6.2.0.bin'
export const vadModel: ModelDownload = {
	url: modelUrl(vadModelFilename),
	size: 885098,
	sha256: '2aa269b785eeb53a82983a20501ddf7c1d9c48e33ab63a41391ac6c9f7fb6987',
}
/** Support files of older versions: nothing reads them any more, but they may still lie in the models folder. */
export const legacyModelFilenames = ['wespeaker_en_voxceleb_CAM++.onnx', 'segmentation-3.0.onnx', 'diar_streaming_sortformer_4spk-v2.q8_0.gguf']

export const llmApiKeyUrl = 'https://console.anthropic.com/settings/keys'
export const llmDefaultMaxTokens = 8192 // https://docs.anthropic.com/en/docs/about-claude/models
export const llmLimitsUrl = 'https://console.anthropic.com/settings/limits'
export const llmCostUrl = 'https://console.anthropic.com/settings/cost'

export const ytDlpAssetNames: Record<string, string> = {
	'windows-x86_64': 'yt-dlp.exe',
	'windows-aarch64': 'yt-dlp_arm64.exe',
	'linux-x86_64': 'yt-dlp_linux',
	'linux-aarch64': 'yt-dlp_linux_aarch64',
	'macos-x86_64': 'yt-dlp_macos',
	'macos-aarch64': 'yt-dlp_macos',
}

export function ytDlpDownloadUrl(version: string, key: string): string {
	return `https://github.com/yt-dlp/yt-dlp/releases/download/${version}/${ytDlpAssetNames[key]}`
}

export const videoExtensions = ['mp4', 'mkv', 'avi', 'mov', 'wmv', 'webm', 'mxf']
export const audioExtensions = ['mp3', 'wav', 'aac', 'flac', 'oga', 'ogg', 'opic', 'opus', 'm4a', 'm4b', 'wma']
export const themes = ['light', 'dark']
export const defaultAutoSummarizeOnFinish = false

/**
 * Default dictation shortcut: Option+Space on macOS, Ctrl+Space elsewhere. Resolved on call rather
 * than at module scope: reading the platform at import time makes this file unimportable outside a
 * webview (and untestable).
 */
export function getDefaultHotkeyShortcut() {
	const isMac = navigator.platform.toUpperCase().includes('MAC')
	return isMac ? 'Alt+Space' : 'Ctrl+Space'
}

/** Global recording uses one portable accelerator on every desktop platform. */
export function getDefaultRecordingShortcut() {
	return 'CmdOrCtrl+Shift+R'
}
