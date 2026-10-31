"""Plain text fallback for escaped Telegram HTML, preserving link destinations."""

from html.parser import HTMLParser


class _PlainNotification(HTMLParser):
    def __init__(self) -> None:
        super().__init__(convert_charrefs=True)
        self.chunks: list[str] = []
        self.link: str | None = None

    def handle_starttag(self, tag: str, attrs: list[tuple[str, str | None]]) -> None:
        if tag == "a":
            self.link = dict(attrs).get("href")

    def handle_endtag(self, tag: str) -> None:
        if tag == "a" and self.link:
            self.chunks.append(f" ({self.link})")
            self.link = None

    def handle_data(self, data: str) -> None:
        self.chunks.append(data)


def plain_html(text: str) -> str:
    parser = _PlainNotification()
    parser.feed(text)
    parser.close()
    return "".join(parser.chunks)
