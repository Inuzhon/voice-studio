use super::*;
use std::io::Write;

#[test]
fn studio_id_keeps_bank_identity_and_rejects_tampering() -> Result<()> {
    let bank = "0xd22595cd38f2e2ed";
    let container = "0x9e5306af84237544";
    let stream = 0x194E5;
    let (id, wave, label) = key(bank, container, stream, 58880);
    assert_eq!(id, "98fc95365a9f7ad4a23f2ca4");
    let map = format!(
        "{id}\taudio.rpf\t{bank}/{container}\t000194E5\t58880\t254730240\t7686498\t1885\t0xbade03cb"
    );
    let r = row(&map)?;
    assert_eq!(
        (r.bank, r.container, r.stream, r.offset, r.size),
        (bank, container, stream, 254730240, 7686498)
    );
    for edit in [
        map.replace(bank, "0x8d69c701181f6777"),
        map.replace("58880", "58881"),
        map.replace("000194E5", "000194E6"),
        map.replace(container, "../folder"),
    ] {
        assert!(row(&edit).is_err());
    }
    let mut tsv = tempfile::NamedTempFile::new()?;
    writeln!(
        tsv,
        "{TSV}\nsingle\t{wave}\t000194E5\t{label}\t\t\t\taudio.rpf\tbank\tname\t{bank}/{container}\t1885\tOpus-mono\t58880"
    )?;
    let items = crate::lines(tsv.path(), &BTreeSet::from([id.clone()]), None, false)?;
    assert_eq!(items.values().next().unwrap()[0].id, id);
    Ok(())
}

#[test]
fn directory_probe_requires_valid_mono_packets_within_entry() -> Result<()> {
    let mut awc = vec![0; 84 + 2048];
    awc[..6].copy_from_slice(b"ADAT\x01\0");
    for (offset, n) in [
        (8, 1u32),
        (12, 44),
        (16, (3 << 29) | 17),
        (44, 400),
        (56, 400),
    ] {
        awc[offset..offset + 4].copy_from_slice(&n.to_le_bytes());
    }
    for (i, t, n, o) in [
        (20, 0x55u64, 2048u64, 84u64),
        (28, 0x76, 32, 44),
        (36, 0xa3, 8, 76),
    ] {
        awc[i..i + 8].copy_from_slice(&((t << 56) | (n << 28) | o).to_le_bytes());
    }
    awc[72..74].copy_from_slice(&[11, 1]);
    awc[84..89].copy_from_slice(&[3, 0, 0x78, 0, 7]);
    let size = awc.len() as u64;
    let mut f = tempfile::tempfile()?;
    f.write_all(&awc)?;
    let mut buf = vec![];
    assert_eq!(probe(&mut f, &mut buf, 0, size)?, (1, vec![(17, 400)], 0));
    assert_eq!(probe(&mut f, &mut buf, 0, size - 1)?, (1, vec![], 1));
    assert!(probe(&mut f, &mut buf, 0, 40).is_err());
    f.seek(SeekFrom::Start(73))?;
    f.write_all(&[2])?;
    assert_eq!(probe(&mut f, &mut buf, 0, size)?, (1, vec![], 0));
    Ok(())
}
