use super::*;

#[test]
fn shard_number_parsing() {
    assert_eq!(shard_number("message_0.db"), Some(0));
    assert_eq!(shard_number("message_12.db"), Some(12));
    assert_eq!(shard_number("message.db"), None);
    assert_eq!(shard_number("message_x.db"), None);
    assert_eq!(shard_number("contact.db"), None);
    assert_eq!(shard_number("message_.db"), None);
}
