import { X } from 'lucide-react'
import { useState } from 'react'
import { m } from '~/paraglide/messages.js'
import { Button } from '~/components/ui/button'
import { Input } from '~/components/ui/input'
import { Textarea } from '~/components/ui/textarea'
import { dictionaryEntries, dictionaryRoom, parseDictionary, serializeDictionary, withHeard, wordsLabel, type Replacement } from '~/lib/tyto/dictionary'
import { SettingsGroup, SettingsNote, rowControlClass, type SettingsViewModel } from './shared'

/**
 * «Словарь» (design round 8): the words Tyto should spell exactly, as chips with a field to add one
 * and a way to paste a whole list. A chip opens «как слышится»: the spellings replaced with the word in
 * the finished text. Underneath: Whisper's initial prompt and the replacements (lib/tyto/dictionary.ts).
 */
export function DictionarySection({ vm }: { vm: SettingsViewModel }) {
	const options = vm.preference.modelOptions
	const prompts = vm.preference.modelMetadata?.capabilities.text_prompts !== false
	const entries = dictionaryEntries(options.init_prompt, options.replacements)
	const words = parseDictionary(options.init_prompt)
	const room = dictionaryRoom(words)
	const [draft, setDraft] = useState('')
	const [pasting, setPasting] = useState(false)
	const [list, setList] = useState('')
	const [open, setOpen] = useState<string | null>(null)
	const opened = entries.find((entry) => entry.word === open)

	function save(next: string[], replacements = options.replacements) {
		vm.preference.setModelOptions({ ...options, init_prompt: serializeDictionary(next), replacements })
	}

	function add(text: string) {
		const added = parseDictionary(text)
		if (!added.length) return
		save([...words, ...added])
		// One new word: ask at once how it is heard; a model that takes no prompts cannot use it otherwise.
		setOpen(added.length === 1 ? added[0] : null)
	}

	return (
		<div className="space-y-6">
			<p className="max-w-[560px] text-[13.5px] leading-[1.55] text-muted-foreground">{m.dictIntro()}</p>

			<SettingsGroup>
				<form
					className="flex gap-2 py-3"
					onSubmit={(event) => {
						event.preventDefault()
						add(draft)
						setDraft('')
					}}>
					<Input
						value={draft}
						onChange={(event) => setDraft(event.target.value)}
						placeholder={m.dictNewWord()}
						aria-label={m.dictNewWord()}
						className={`flex-1 ${rowControlClass}`}
					/>
					<Button type="submit" variant="outline" size="sm" className="h-9" disabled={!draft.trim()}>
						{m.dictAdd()}
					</Button>
				</form>

				{entries.length > 0 && (
					<ul aria-label={m.setDictionary()} className="flex flex-wrap gap-1.5 py-3">
						{entries.map(({ word, heard }) => (
							<li key={word} className="tyto-dict-chip" data-open={word === open}>
								<button type="button" className="tyto-dict-word" aria-expanded={word === open} onClick={() => setOpen(word === open ? null : word)}>
									{word}
									{heard.length > 0 && <span className="text-muted-foreground">{heard.length}</span>}
								</button>
								<button
									type="button"
									aria-label={m.dictRemove({ word })}
									onClick={() =>
										save(
											words.filter((other) => other !== word),
											withHeard(options.replacements, word, ''),
										)
									}>
									<X aria-hidden className="h-3 w-3" />
								</button>
							</li>
						))}
					</ul>
				)}

				{opened && (
					<HeardEditor
						key={opened.word}
						entry={opened}
						onSave={(text) => save([...words, opened.word], withHeard(options.replacements, opened.word, text))}
						onClose={() => setOpen(null)}
					/>
				)}

				<div className="flex items-center justify-between gap-4 py-3 text-xs text-muted-foreground">
					<span>
						{wordsLabel(entries.length)}
						{prompts && ` · ${room.more > 0 ? m.dictRoom({ count: String(room.more) }) : m.dictFull()}`}
					</span>
					{!pasting && (
						<Button variant="ghost" size="sm" onClick={() => setPasting(true)}>
							{m.dictPaste()}
						</Button>
					)}
				</div>

				{pasting && (
					<div className="space-y-2 py-3">
						<Textarea
							autoFocus
							value={list}
							onChange={(event) => setList(event.target.value)}
							placeholder={m.dictPasteHint()}
							aria-label={m.dictPaste()}
							className="min-h-24 resize-none rounded-lg text-sm"
						/>
						<div className="flex justify-end gap-2">
							<Button
								variant="ghost"
								size="sm"
								onClick={() => {
									setPasting(false)
									setList('')
								}}>
								{m.dictCancel()}
							</Button>
							<Button
								size="sm"
								disabled={!list.trim()}
								onClick={() => {
									add(list)
									setList('')
									setPasting(false)
								}}>
								{m.dictPasteAdd()}
							</Button>
						</div>
					</div>
				)}

				{!prompts && entries.some((entry) => !entry.heard.length) && <SettingsNote>{m.dictNeedsHeard()}</SettingsNote>}
			</SettingsGroup>
		</div>
	)
}

/** The spellings of one word, saved on Enter or when the field loses focus, so closing never drops them. */
function HeardEditor({ entry, onSave, onClose }: { entry: Replacement; onSave: (text: string) => void; onClose: () => void }) {
	const [text, setText] = useState(entry.heard.join(', '))
	const save = () => parseDictionary(text).join() !== entry.heard.join() && onSave(text)
	return (
		<form
			className="space-y-1.5 py-3"
			onSubmit={(event) => {
				event.preventDefault()
				save()
				onClose()
			}}>
			<label htmlFor="dict-heard" className="text-[13px] font-medium">
				{m.dictHeard({ word: entry.word })}
			</label>
			<Input
				id="dict-heard"
				autoFocus
				value={text}
				onChange={(event) => setText(event.target.value)}
				onBlur={save}
				placeholder={m.dictHeardHint()}
				className={rowControlClass}
			/>
			<p className="text-xs text-muted-foreground">{m.dictHeardInfo()}</p>
		</form>
	)
}
