# Attachments

A URI-based attachment trait.

## Usage

```rust
use jp_attachment::{Handler, Resource};
use std::error::Error;

pub struct MyAttachmentHandler(Vec<Resource>);

impl Handler for MyAttachmentHandler {
    fn scheme(&self) -> &'static str {
        "my-scheme"
    }

    // Parse and validate the URL, returning its canonical representation.
    fn canonical(&self, uri: &Url) -> Result<Url, Box<dyn Error>> {
        Ok(uri.clone())
    }

    fn add(&mut self, uri: &Url) -> Result<(), Box<dyn Error>> {
        let resource = url_to_resource(uri);
        self.0.push(resource);
    }

    fn remove(&mut self, uri: &Url) -> Result<(), Box<dyn Error>> {
        let resource = url_to_resource(uri);
        self.0.remove(&resource);
    }

    fn get(&self, cwd: &Path) -> Result<Vec<Resource>, Box<dyn Error>> {
        self.0.clone()
    }
}

fn url_to_resource(_: &Url) -> Resource {
    todo!()
}
```
