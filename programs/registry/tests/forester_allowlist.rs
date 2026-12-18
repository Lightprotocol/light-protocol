use anchor_lang::{error::Error as AnchorError, prelude::Pubkey};
use light_registry::{
    epoch::register_epoch::{process_register_for_epoch, EpochPda, ForesterEpochPda},
    errors::RegistryError,
    protocol_config::state::ProtocolConfig,
    selection::forester::{ForesterConfig, ForesterPda},
    ALLOWED_FORESTERS,
};

fn test_epoch_pda() -> EpochPda {
    EpochPda {
        epoch: 0,
        protocol_config: ProtocolConfig {
            genesis_slot: 0,
            registration_phase_length: 10,
            active_phase_length: 100,
            report_work_phase_length: 10,
            min_weight: 1,
            slot_length: 10,
            network_fee: 5000,
            ..Default::default()
        },
        total_work: 0,
        registered_weight: 0,
    }
}

#[test]
fn test_register_for_epoch_enforces_allowed_foresters() {
    let unauthorized = Pubkey::new_unique();
    let mut forester_pda = ForesterPda {
        authority: unauthorized,
        config: ForesterConfig::default(),
        active_weight: 100,
        ..Default::default()
    };
    let mut forester_epoch_pda = ForesterEpochPda::default();
    let mut epoch_pda = test_epoch_pda();

    let res = process_register_for_epoch(
        &unauthorized,
        &mut forester_pda,
        &mut forester_epoch_pda,
        &mut epoch_pda,
        0,
    );
    assert_eq!(res, Err(AnchorError::from(RegistryError::InvalidForester)));
    assert_eq!(epoch_pda.registered_weight, 0);

    for allowed in ALLOWED_FORESTERS {
        let mut forester_pda = ForesterPda {
            authority: allowed,
            config: ForesterConfig::default(),
            active_weight: 100,
            ..Default::default()
        };
        let mut forester_epoch_pda = ForesterEpochPda::default();
        let prev_weight = epoch_pda.registered_weight;

        process_register_for_epoch(
            &allowed,
            &mut forester_pda,
            &mut forester_epoch_pda,
            &mut epoch_pda,
            0,
        )
        .expect("allowlisted forester should register for epoch");
        assert_eq!(forester_epoch_pda.authority, allowed);
        assert_eq!(forester_epoch_pda.forester_index, prev_weight);
        assert_eq!(epoch_pda.registered_weight, prev_weight + 100);
    }
}
