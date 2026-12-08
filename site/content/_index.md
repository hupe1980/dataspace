+++
title = "dataspace"
template = "index.html"

[[extra.faq]]
q = "What is the Dataspace Protocol?"
a = "The Eclipse Dataspace Protocol defines how two participants of a data space find each other's data (catalog), agree on the terms of use (contract negotiation, with ODRL policies) and move the data (transfer process). Version 2025-1 is the current release; it is being standardised as ISO/IEC 26450."

[[extra.faq]]
q = "Can I use the dataspace crate today?"
a = "Not yet. Version 0.0.1 reserves the name and holds the project setup; the first release brings the catalog, contract negotiation and transfer process as state machines."

[[extra.faq]]
q = "Does it include an HTTP server?"
a = "No. The crate is sans-I/O: its state machines take and return messages, and the caller carries them over the HTTP server or client it already uses."
+++
