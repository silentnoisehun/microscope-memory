# certXiv v10 replay

Root `verify.py` is the default replay: Section 3.6, 18 sources/topic, 40 topics. Data are gzip files base64-encoded for text transport (`*.gz.b64`); verify.py decodes them in memory. No network, no private data.
