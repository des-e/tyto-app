"""GigaAM v4 by default: the offer on the main screen and «Модели». Run `npx vite --port 5191` in desktop/, then this file."""
import os
from playwright.sync_api import sync_playwright

EXE = os.path.expanduser("~/AppData/Local/ms-playwright/chromium-1234/chrome-win64/chrome.exe")
HERE = os.path.dirname(os.path.abspath(__file__))
with sync_playwright() as p:
    for name in ("light", "dark"):
        b = p.chromium.launch(executable_path=EXE)
        pg = b.new_page(viewport={"width": 1200, "height": 800}, locale="ru-RU", color_scheme=name)
        pg.add_init_script("localStorage.setItem('PARAGLIDE_LOCALE', 'ru-RU');")
        pg.goto("http://localhost:5191/")
        pg.wait_for_timeout(6000)
        pg.evaluate("document.getElementById('__vibe-mock-toolbar')?.remove()")
        pg.screenshot(path=f"{HERE}/1-home-{name}.png")
        pg.get_by_text("Настройки", exact=True).first.click(); pg.wait_for_timeout(1000)
        pg.get_by_role("navigation", name="Настройки").get_by_role("button", name="Модели", exact=True).click(); pg.wait_for_timeout(700)
        pg.screenshot(path=f"{HERE}/2-models-{name}.png")
        b.close()
