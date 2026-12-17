---
overcoil: 1
name: open-web-page
title: Open a web page
risk: low
cwd: /tmp
params:
  - name: url
    type: text
    pattern: "https://.+"
---

# Open a web page

Opens an HTTPS address in the default browser.

## Run

```argv
["open", {"param": "url"}]
```
