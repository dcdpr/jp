use indexmap::IndexMap;
use test_log::test;

use super::*;

#[test]
fn test_output_try_to_xml() {
    let output = Output {
        stdout: Some("Testing output".to_string()),
        stderr: None,
        code: 0,
    };

    let xml = output.try_to_xml().unwrap();
    assert_eq!(xml, indoc::indoc! {"
            <Output>
              <stdout>Testing output</stdout>
              <code>0</code>
            </Output>"});
}

#[test]
fn test_uri_to_command_hierarchical() {
    let cases = [
        (
            "cmd://ls",
            Ok(Command {
                cmd: "ls".to_string(),
                args: vec![],
                description: None,
            }),
        ),
        (
            "cmd://ls?description=hello%20world",
            Ok(Command {
                cmd: "ls".to_string(),
                args: vec![],
                description: Some("hello world".to_string()),
            }),
        ),
        (
            "cmd://ls?arg=%2Dlah",
            Ok(Command {
                cmd: "ls".to_string(),
                args: vec!["-lah".to_string()],
                description: None,
            }),
        ),
        (
            "cmd://ls?arg=%2Dlah&description=hello%20world",
            Ok(Command {
                cmd: "ls".to_string(),
                args: vec!["-lah".to_string()],
                description: Some("hello world".to_string()),
            }),
        ),
        (
            "cmd://git?arg=diff&arg=%2D%2Dcached",
            Ok(Command {
                cmd: "git".to_string(),
                args: vec!["diff".to_string(), "--cached".to_string()],
                description: None,
            }),
        ),
        (
            "cmd://ls?arg=%2Dl&arg=%2Da&arg=%2Dh",
            Ok(Command {
                cmd: "ls".to_string(),
                args: vec!["-l".to_string(), "-a".to_string(), "-h".to_string()],
                description: None,
            }),
        ),
        (
            "cmd://?arg=%2Dl&arg=%2Da&arg=%2Dh",
            Err("Invalid command URI"),
        ),
        (
            "cmd://date?arg=%2B%25Y%2D%25m%2D%25d&description=Current%20Date",
            Ok(Command {
                cmd: "date".to_string(),
                args: vec!["+%Y-%m-%d".to_string()],
                description: Some("Current Date".to_string()),
            }),
        ),
    ];

    for (uri, expected) in cases {
        let uri = Url::parse(uri).unwrap();
        let command = uri_to_command(&uri).map_err(|e| e.to_string());
        assert_eq!(command, expected.map_err(str::to_string));

        if let Ok(command) = command {
            assert_eq!(command.to_uri("cmd").unwrap(), uri);
        }
    }
}

#[tokio::test]
async fn percent_escapes_reach_the_command_as_literal_arguments() {
    let root = camino_tempfile::tempdir().unwrap();
    let uri = Url::parse("cmd://printf?arg=%25s&arg=literal%2520text").unwrap();
    let mut commands = Commands::default();
    commands.add(&uri, root.path()).await.unwrap();

    let attachments = commands
        .get(root.path(), Client::new(IndexMap::default()))
        .await
        .unwrap();
    assert_eq!(attachments, vec![Attachment::text(
        "printf %s literal%20text",
        "<Output>\n  <stdout>literal%20text</stdout>\n  <code>0</code>\n</Output>",
    )]);
    assert_eq!(commands.list().await.unwrap(), vec![uri]);
}

#[test]
fn argument_aliases_decode_percent_escapes_once() {
    let uri = Url::parse(
        "cmd://printf?arg=%2520&args=%25FF&arg[]=%2B&args[]=two+words&description=%2520",
    )
    .unwrap();
    assert_eq!(uri_to_command(&uri).unwrap(), Command {
        cmd: "printf".to_owned(),
        args: vec![
            "%20".to_owned(),
            "%FF".to_owned(),
            "+".to_owned(),
            "two words".to_owned()
        ],
        description: Some("%20".to_owned()),
    });
}

#[test]
fn test_uri_to_command_opaque() {
    let cases = [
        (
            "cmd:ls",
            Ok(Command {
                cmd: "ls".to_string(),
                args: vec![],
                description: None,
            }),
        ),
        (
            "cmd:git diff --cached",
            Ok(Command {
                cmd: "git".to_string(),
                args: vec!["diff".to_string(), "--cached".to_string()],
                description: None,
            }),
        ),
        (
            "cmd:ls -l -a -h",
            Ok(Command {
                cmd: "ls".to_string(),
                args: vec!["-l".to_string(), "-a".to_string(), "-h".to_string()],
                description: None,
            }),
        ),
        (
            "cmd:git commit -m 'hello world'",
            Ok(Command {
                cmd: "git".to_string(),
                args: vec![
                    "commit".to_string(),
                    "-m".to_string(),
                    "hello world".to_string(),
                ],
                description: None,
            }),
        ),
        (
            "cmd:git diff --cached?description=staged changes",
            Ok(Command {
                cmd: "git".to_string(),
                args: vec!["diff".to_string(), "--cached".to_string()],
                description: Some("staged changes".to_string()),
            }),
        ),
        ("cmd:", Err("Empty command")),
    ];

    for (uri, expected) in cases {
        let uri = Url::parse(uri).unwrap();
        let command = uri_to_command(&uri).map_err(|e| e.to_string());
        assert_eq!(command, expected.map_err(str::to_string));
    }
}

#[tokio::test]
async fn test_commands_get_missing_binary_names_command() {
    let commands = Commands(
        std::iter::once(Command {
            cmd: "jp-definitely-missing-binary".to_owned(),
            args: vec!["--check".to_owned()],
            description: None,
        })
        .collect(),
    );

    let root = camino_tempfile::tempdir().unwrap();
    let client = Client::new(IndexMap::default());
    let err = commands
        .get(root.path(), client)
        .await
        .expect_err("spawning a missing binary should error");

    let msg = err.to_string();
    assert!(
        msg.contains("jp-definitely-missing-binary"),
        "error should name the failing command, got: {msg}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_signaled_command_is_not_reported_as_successful() {
    let root = camino_tempfile::tempdir().unwrap();
    let mut commands = Commands::default();
    commands
        .add(
            &Url::parse("cmd://sh?arg=-c&arg=kill%20-TERM%20%24%24").unwrap(),
            root.path(),
        )
        .await
        .unwrap();

    let attachments = commands
        .get(root.path(), Client::new(IndexMap::default()))
        .await
        .unwrap();
    assert_eq!(attachments, vec![Attachment::text(
        "sh -c kill -TERM $$",
        "<Output>\n  <code>-1</code>\n</Output>",
    )]);
}

#[tokio::test]
async fn test_commands_get() {
    let commands = Commands(
        vec![
            Command {
                cmd: "ls".to_owned(),
                args: vec![],
                description: None,
            },
            Command {
                cmd: "ls".to_owned(),
                args: vec!["-a".to_owned()],
                description: None,
            },
            Command {
                cmd: "false".to_owned(),
                args: vec![],
                description: Some("Run false".to_owned()),
            },
        ]
        .into_iter()
        .collect(),
    );

    let root = camino_tempfile::tempdir().unwrap();
    let path = root.path();
    std::fs::create_dir_all(path.join("dir")).unwrap();
    std::fs::write(path.join("file1"), "").unwrap();
    std::fs::write(path.join("file2"), "").unwrap();

    let client = Client::new(IndexMap::default());
    let attachments = commands.get(path, client).await.unwrap();
    assert_eq!(attachments, vec![
        Attachment::text("false", indoc::indoc! {"
                    <Output>
                      <code>1</code>
                    </Output>"},)
        .with_description("Run false"),
        Attachment::text("ls", indoc::indoc! {"
                    <Output>
                      <stdout>dir\nfile1\nfile2\n</stdout>
                      <code>0</code>
                    </Output>"},),
        Attachment::text("ls -a", indoc::indoc! {"
                    <Output>
                      <stdout>.\n..\ndir\nfile1\nfile2\n</stdout>
                      <code>0</code>
                    </Output>"},),
    ]);
}
