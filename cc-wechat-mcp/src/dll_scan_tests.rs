use super::*;

fn make_pattern(imms: [[u8; 8]; 4]) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(&[0x90, 0x90]); // 前导噪声
    for (i, imm) in imms.iter().enumerate() {
        v.extend_from_slice(&[0x48, 0xBA]);
        v.extend_from_slice(imm);
        if i < 3 {
            v.extend_from_slice(&[0x00, 0x11, 0x22]); // 3 字节间隔（最短）
        }
    }
    v.extend_from_slice(&[0x33, 0x44, 0x55]); // 3 字节间隔
    v.extend_from_slice(&[0x48, 0x85, 0xC0]); // test rax, rax
    v
}

#[test]
fn scan_finds_32byte_key() {
    let imms = [
        [1, 2, 3, 4, 5, 6, 7, 8],
        [9, 10, 11, 12, 13, 14, 15, 16],
        [17, 18, 19, 20, 21, 22, 23, 24],
        [25, 26, 27, 28, 29, 30, 31, 32],
    ];
    let data = make_pattern(imms);
    let keys = scan_internal_keys(&data);
    assert_eq!(keys.len(), 1);
    let mut expect = [0u8; 32];
    for (i, imm) in imms.iter().enumerate() {
        expect[i * 8..i * 8 + 8].copy_from_slice(imm);
    }
    assert_eq!(keys[0], expect);
}

#[test]
fn scan_rejects_incomplete_pattern() {
    // 只有 3 个 48 BA，缺第 4 个，应无命中
    let mut v = Vec::new();
    for _ in 0..3 {
        v.extend_from_slice(&[0x48, 0xBA]);
        v.extend_from_slice(&[0u8; 8]);
        v.extend_from_slice(&[0, 0, 0]);
    }
    v.extend_from_slice(&[0x48, 0x85, 0xC0]);
    assert!(scan_internal_keys(&v).is_empty());
}

#[test]
fn parse_minimal_pe_code_section() {
    // 手工造一个单节 PE，节数据里埋一段模式。
    let imms = [[1u8; 8], [2u8; 8], [3u8; 8], [4u8; 8]];
    let section_data = make_pattern(imms);

    let e_lfanew = 0x40usize;
    let sect_table = e_lfanew + 4 + 20; // 无 optional header
    let data_off = sect_table + 40;

    let mut pe = vec![0u8; data_off];
    pe[0] = b'M';
    pe[1] = b'Z';
    pe[0x3C..0x40].copy_from_slice(&(e_lfanew as u32).to_le_bytes());
    pe[e_lfanew..e_lfanew + 4].copy_from_slice(b"PE\0\0");
    let coff = e_lfanew + 4;
    pe[coff + 2..coff + 4].copy_from_slice(&1u16.to_le_bytes()); // NumberOfSections
    pe[coff + 16..coff + 18].copy_from_slice(&0u16.to_le_bytes()); // SizeOfOptionalHeader
                                                                   // section header
    pe[sect_table..sect_table + 5].copy_from_slice(b".text");
    pe[sect_table + 16..sect_table + 20]
        .copy_from_slice(&(section_data.len() as u32).to_le_bytes()); // SizeOfRawData
    pe[sect_table + 20..sect_table + 24].copy_from_slice(&(data_off as u32).to_le_bytes()); // PointerToRawData
    pe[sect_table + 36..sect_table + 40]
        .copy_from_slice(&(IMAGE_SCN_CNT_CODE | IMAGE_SCN_MEM_EXECUTE).to_le_bytes());
    pe.extend_from_slice(&section_data);

    let sections = code_sections(&pe).unwrap();
    assert_eq!(sections.len(), 1);
    let keys = scan_internal_keys(sections[0]);
    assert_eq!(keys.len(), 1);
}
