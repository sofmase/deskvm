"""Replace a prepared cache while preserving a workspace parked by the previous build."""
import argparse
import hashlib
import json
from pathlib import Path
import runpy

fixture=runpy.run_path(str(Path(__file__).with_name('test_prepared_os.py')))


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    for flag in ('binary','previous-binary','template','output'):
        parser.add_argument('--'+flag,type=Path,required=True)
    args=parser.parse_args()
    if args.output.exists():parser.error('choose a new output file')
    args.output.parent.mkdir(parents=True,exist_ok=True)
    fx=fixture['Fixture'](args)
    fx.lib.binary=args.previous_binary.resolve(strict=True)
    report={'status':'running','checks':[],
            'binary_sha256':hashlib.sha256(args.binary.read_bytes()).hexdigest(),
            'previous_binary_sha256':hashlib.sha256(args.previous_binary.read_bytes()).hexdigest()}
    try:
        fx.lib.start();fx.key=fixture['profile']['project'](fx.lib)
        old=fx.ready(fx.acquire(ttl=600));identity=fx.identity(old)
        assert fx.execute(old,['sh','-c','echo kept > upgrade-file; test ! -e /etc/systemd/system-generators/systemd-ssh-generator'])['exit_code']==0
        old_cache=fx.current();assert len(old_cache)==1
        parked=fx.lib.rpc(fx.key,'lifecycle',session=old['session'],run=old['run'],version=old['version'],
                         operation='park',request_id=fx.ident())['workspace']
        parked=fixture['until'](lambda:fx.state(parked),lambda s:s['phase']=='parked',seconds=60)
        fx.lib.stop()
        fx.lib.binary=args.binary.resolve(strict=True)
        fx.lib.start()
        fresh=fx.ready(fx.acquire())
        new_cache=fx.current()
        assert len(new_cache)==1 and new_cache!=old_cache and not old_cache[0].exists()
        assert fx.execute(fresh,['readlink','/etc/systemd/system-generators/systemd-ssh-generator'])['stdout'].strip()=='/dev/null'
        assert fx.execute(fresh,['sh','-c','test ! -e upgrade-file'])['exit_code']==0
        report['checks'].append('New recipe replaced the old cache; fresh clone has SSH exclusion and no old workspace writes')
        parked=fx.state(parked)
        resumed=fx.lib.rpc(fx.key,'lifecycle',session=parked['session'],run=parked['run'],version=parked['version'],
                          operation='resume',request_id=fx.ident())['workspace']
        resumed=fx.ready(resumed)
        assert fx.identity(resumed)['boot']==identity['boot']
        assert fx.execute(resumed,['cat','upgrade-file'])['stdout'].strip()=='kept'
        assert fx.execute(resumed,['sh','-c','test ! -e /etc/systemd/system-generators/systemd-ssh-generator'])['exit_code']==0
        report['checks'].append('Previous-build parked VM resumed with original boot, files and configuration after cache replacement')
        fx.end(resumed);fx.end(fresh)
        report['status']='passed'
    except Exception as error:
        report.update(status='failed',error=str(error))
    finally:
        report['cleanup']=fixture['profile']['retire'](fx.lib)
        if not report['cleanup']['retired'] or report['cleanup']['errors']:report['status']='failed'
        args.output.write_text(json.dumps(report,indent=2)+'\n')
    print(json.dumps(report,indent=2),flush=True)
    return report['status']!='passed'


if __name__=='__main__':
    raise SystemExit(main())
