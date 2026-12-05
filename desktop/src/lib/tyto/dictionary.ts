import { m } from '~/paraglide/messages.js'
import { getLocale } from '~/paraglide/runtime.js'

/**
 * «Словарь» is a list of words with, for each, the ways a model writes it down instead. The words are
 * Whisper's initial prompt, joined with commas, so a prompt written by hand before the dictionary existed
 * opens as words too. The other spellings are replaced in the finished text and work with any model.
 */

export interface Replacement {
	word: string
	heard: string[]
}

/**
 * How GigaAM v4 spells these on real calls. «один с» is left out on purpose: it is also plain Russian.
 * The check on our recordings is tyto-ai/bakeoff/asr/dictionary.py, with the same list.
 */
export const DEFAULT_REPLACEMENTS: Replacement[] = [
	{ word: '1С', heard: ['один эс', 'один эска', 'один эски', 'один эске', 'один эску', 'один эской'] },
	{ word: 'CRM', heard: ['срм', 'срмка', 'срмки', 'срмке', 'срмку', 'срмкой', 'сирэм', 'сирм', 'сэрэм', 'сиэрм', 'сиэрэм', 'си эр эм'] },
]

/** Bumped whenever DEFAULT_REPLACEMENTS learns a spelling, so saved dictionaries get it once. */
export const DEFAULT_REPLACEMENTS_VERSION = 2

/**
 * A dictionary saved with an older built-in list: its built-in words get the spellings added since.
 * A word the user removed stays removed, and spellings they removed from a word come back only if new.
 */
export function upgradeReplacements(saved: Replacement[], from: number, since: Record<number, Replacement[]> = ADDED_SINCE): Replacement[] {
	const added = Object.entries(since)
		.filter(([version]) => Number(version) > from)
		.flatMap(([, entries]) => entries)
	return saved.map((entry) => {
		const extra = added.filter((add) => key(add.word) === key(entry.word)).flatMap((add) => add.heard)
		const known = new Set(entry.heard.map(key))
		return { ...entry, heard: [...entry.heard, ...extra.filter((heard) => !known.has(key(heard)))] }
	})
}

/** What each version added to DEFAULT_REPLACEMENTS. */
const ADDED_SINCE: Record<number, Replacement[]> = {
	2: [{ word: 'CRM', heard: ['сиэрм', 'сиэрэм'] }],
}

const key = (word: string) => word.toLocaleLowerCase()

/** Every word of the dictionary once: those of the prompt, then those that only have replacements. */
export function dictionaryEntries(prompt: string | undefined | null, replacements: Replacement[] = []): Replacement[] {
	const heard = new Map(replacements.map((entry) => [key(entry.word), entry.heard]))
	const words = parseDictionary(prompt)
	const known = new Set(words.map(key))
	return [...words.map((word) => ({ word, heard: heard.get(key(word)) ?? [] })), ...replacements.filter((entry) => !known.has(key(entry.word)))]
}

/** The replacements with the spellings of one word set; none left removes it. */
export function withHeard(replacements: Replacement[] = [], word: string, text: string): Replacement[] {
	const heard = parseDictionary(text)
	const rest = replacements.filter((entry) => key(entry.word) !== key(word))
	return heard.length ? [...rest, { word, heard }] : rest
}

/** Whisper reads at most this many prompt tokens (half of its 448-token context). */
export const PROMPT_TOKENS = 224

/** The words in a stored prompt: split on commas, semicolons and line breaks, blanks and repeats dropped. */
export function parseDictionary(prompt: string | undefined | null): string[] {
	const seen = new Set<string>()
	const words: string[] = []
	for (const raw of (prompt ?? '').split(/[,;\n]+/)) {
		const word = raw.trim().replace(/\s+/g, ' ')
		const key = word.toLocaleLowerCase()
		if (!word || seen.has(key)) continue
		seen.add(key)
		words.push(word)
	}
	return words
}

export function serializeDictionary(words: string[]): string {
	return parseDictionary(words.join(',')).join(', ')
}

/**
 * Rough token cost of a word in Whisper's tokenizer: Cyrillic splits into more pieces than Latin
 * (about 2.5 letters a token against 4), plus one for the comma and space between words.
 */
export function wordTokens(word: string): number {
	let tokens = 0
	for (const char of word) tokens += /[Ѐ-ӿ]/.test(char) ? 0.4 : 0.25
	return Math.ceil(tokens) + 1
}

/** Tokens the words take, and about how many more words of the same kind fit. */
export function dictionaryRoom(words: string[]): { used: number; more: number } {
	const used = words.reduce((total, word) => total + wordTokens(word), 0)
	const average = words.length ? used / words.length : 4
	return { used, more: Math.max(0, Math.floor((PROMPT_TOKENS - used) / average)) }
}

/** «12 слов», «1 слово», «3 слова» from the locale's plural rules. */
export function wordsLabel(count: number) {
	const form = new Intl.PluralRules(getLocale()).select(count)
	const value = { count: String(count) }
	if (form === 'one') return m.setWordsOne(value)
	if (form === 'few') return m.setWordsFew(value)
	return m.setWordsMany(value)
}
