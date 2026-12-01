//! The iAP2 profile's SDP record (libs/bluetooth "Runtime registration"
//! item 1) in the XML form BlueZ's `ServiceRecord` profile option takes.

/// The iAP2 service UUID.
pub const IAP2_UUID: &str = "00000000-deca-fade-deca-deafdecacafe";
/// The UUID head units look for in the extended inquiry response.
pub const CARPLAY_UUID: &str = "2d8d2466-e14d-451c-88bc-7301abea291a";
/// The iAP2 profile and service name.
pub const SERVICE_NAME: &str = "Wireless iAP";
/// RFCOMM channel tried first.
pub const DEFAULT_CHANNEL: u8 = 1;

/// Builds the record for the iAP2 profile on `channel`.
pub fn iap2_record(channel: u8) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" ?>
<record>
  <attribute id="0x0001">
    <sequence>
      <uuid value="{IAP2_UUID}" />
    </sequence>
  </attribute>
  <attribute id="0x0004">
    <sequence>
      <sequence>
        <uuid value="0x0100" />
      </sequence>
      <sequence>
        <uuid value="0x0003" />
        <uint8 value="0x{channel:02x}" />
      </sequence>
    </sequence>
  </attribute>
  <attribute id="0x0005">
    <sequence>
      <uuid value="0x1002" />
    </sequence>
  </attribute>
  <attribute id="0x0006">
    <sequence>
      <uint16 value="0x656e" />
      <uint16 value="0x006a" />
      <uint16 value="0x0100" />
    </sequence>
  </attribute>
  <attribute id="0x0008">
    <uint8 value="0xff" />
  </attribute>
  <attribute id="0x0009">
    <sequence>
      <sequence>
        <uuid value="0x1101" />
        <uint16 value="0x0102" />
      </sequence>
    </sequence>
  </attribute>
  <attribute id="0x0100">
    <text value="{SERVICE_NAME}" />
  </attribute>
</record>
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Attribute ids in the order they appear.
    fn attribute_ids(xml: &str) -> Vec<&str> {
        xml.match_indices("<attribute id=\"")
            .map(|(i, m)| &xml[i + m.len()..i + m.len() + 6])
            .collect()
    }

    #[test]
    fn record_has_every_attribute_in_order() {
        let xml = iap2_record(1);
        assert_eq!(
            attribute_ids(&xml),
            [
                "0x0001", "0x0004", "0x0005", "0x0006", "0x0008", "0x0009", "0x0100"
            ]
        );
    }

    #[test]
    fn record_values() {
        let xml = iap2_record(1);
        assert!(xml.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\" ?>\n<record>"));
        assert!(xml.contains("<uuid value=\"00000000-deca-fade-deca-deafdecacafe\" />"));
        // L2CAP, then RFCOMM with the channel.
        let l2cap = xml.find("<uuid value=\"0x0100\" />").unwrap();
        let rfcomm = xml.find("<uuid value=\"0x0003\" />").unwrap();
        assert!(l2cap < rfcomm);
        assert!(
            xml[rfcomm..]
                .starts_with("<uuid value=\"0x0003\" />\n        <uint8 value=\"0x01\" />")
        );
        // Public browse root; en, UTF-8 (MIBenum 106), base 0x0100.
        assert!(xml.contains("<uuid value=\"0x1002\" />"));
        assert!(xml.contains(
            "<uint16 value=\"0x656e\" />\n      <uint16 value=\"0x006a\" />\n      <uint16 value=\"0x0100\" />"
        ));
        assert!(xml.contains("<attribute id=\"0x0008\">\n    <uint8 value=\"0xff\" />"));
        // Serial Port, version 0x0102.
        assert!(xml.contains("<uuid value=\"0x1101\" />\n        <uint16 value=\"0x0102\" />"));
        assert!(xml.contains("<text value=\"Wireless iAP\" />"));
    }

    #[test]
    fn record_tags_balance() {
        let xml = iap2_record(1);
        for tag in ["record", "attribute", "sequence"] {
            let open =
                xml.matches(&format!("<{tag}>")).count() + xml.matches(&format!("<{tag} ")).count();
            let close = xml.matches(&format!("</{tag}>")).count();
            assert_eq!(open, close, "{tag}");
        }
    }

    #[test]
    fn channel_goes_in_the_rfcomm_descriptor() {
        assert!(iap2_record(30).contains("<uint8 value=\"0x1e\" />"));
        assert_eq!(iap2_record(1).matches("<uint8 ").count(), 2);
    }
}
